// @exact/haptics real Web host adapter (LLP 1210.005 D2/D4, P12, P14).
// Compiles AHAP-compatible haptic events into navigator.vibrate() timing envelopes with zero global state.

export const PACKAGE_ID = "@exact/haptics";
export const LINK_SYMBOLS = Object.freeze(["exact_pkg_haptics_waveforms"]);
export const MAX_PATTERN_EVENTS = 256;

export class ExactModuleError extends Error {
  constructor(code, message) {
    super(message || code);
    this.name = "ExactModuleError";
    this.code = code;
  }
}

export function compileWebVibrationPattern(events) {
  if (!Array.isArray(events) || events.length === 0) {
    throw new ExactModuleError("EmptyPattern", "haptic pattern must contain at least one event");
  }
  if (events.length > MAX_PATTERN_EVENTS) {
    throw new ExactModuleError("InvalidParameter", `pattern exceeds ${MAX_PATTERN_EVENTS} events`);
  }
  const sorted = [...events].sort((a, b) => (a.timeMs || 0) - (b.timeMs || 0));
  const pattern = [];
  let cursorMs = 0;

  for (const ev of sorted) {
    const intensity = Number(ev.intensity ?? 1);
    const sharpness = Number(ev.sharpness ?? 0.5);
    if (
      !Number.isFinite(intensity) ||
      !Number.isFinite(sharpness) ||
      intensity < 0 ||
      intensity > 1 ||
      sharpness < 0 ||
      sharpness > 1
    ) {
      throw new ExactModuleError(
        "InvalidParameter",
        "intensity and sharpness must be finite numbers in 0..1",
      );
    }
    const kind = ev.kind === "continuous" ? "continuous" : "transient";
    const rawDuration = Math.round(Number(ev.durationMs ?? 15));
    if (kind === "continuous" && rawDuration <= 0) {
      throw new ExactModuleError(
        "InvalidParameter",
        "continuous haptic event requires durationMs > 0",
      );
    }
    const timeMs = Math.max(0, Math.round(Number(ev.timeMs ?? 0)));
    const pauseMs = Math.max(0, timeMs - cursorMs);
    if (pattern.length === 0 && pauseMs > 0) {
      pattern.push(0, pauseMs);
    } else if (pattern.length > 0) {
      pattern.push(pauseMs);
    }
    const dur =
      kind === "transient" ? Math.min(40, Math.max(10, rawDuration)) : rawDuration;
    pattern.push(dur);
    cursorMs = timeMs + dur;
  }
  return pattern;
}

export function createHapticsAdapter(options = {}) {
  const hostNavigator =
    options.navigator ?? (typeof navigator !== "undefined" ? navigator : null);
  let destroyed = false;

  async function playPattern(args = {}, callOptions = {}) {
    if (destroyed) {
      throw new ExactModuleError("Destroyed", "haptics adapter has been destroyed");
    }
    const { signal } = callOptions;
    if (signal?.aborted) {
      throw new ExactModuleError("Cancelled", "haptic playback aborted");
    }
    const events =
      args && Array.isArray(args.events)
        ? args.events
        : [{ kind: "transient", timeMs: 0, durationMs: 15, intensity: 0.8, sharpness: 0.5 }];
    const timings = compileWebVibrationPattern(events);
    if (!hostNavigator || typeof hostNavigator.vibrate !== "function") {
      throw new ExactModuleError("DeclaredRefusal", "navigator.vibrate is unavailable");
    }
    if (signal && typeof signal.addEventListener === "function") {
      signal.addEventListener(
        "abort",
        () => {
          try {
            hostNavigator.vibrate(0);
          } catch (_) {}
        },
        { once: true },
      );
    }
    hostNavigator.vibrate(timings);
  }

  function destroy() {
    destroyed = true;
    try {
      if (hostNavigator && typeof hostNavigator.vibrate === "function") {
        hostNavigator.vibrate(0);
      }
    } catch (_) {}
  }

  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    playPattern,
    destroy,
  });
}

export async function playPattern(args, options = {}) {
  const adapter = createHapticsAdapter(options);
  return adapter.playPattern(args, options);
}
