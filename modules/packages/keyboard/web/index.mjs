// @exact/keyboard real Web host adapter (LLP 1210.005 D2/D4, P12, P14).
// Uses VirtualKeyboard API / VisualViewport geometry and activeElement.blur() with zero globals.

export const PACKAGE_ID = "@exact/keyboard";
export const LINK_SYMBOLS = Object.freeze(["exact_pkg_keyboard_core"]);

export class ExactModuleError extends Error {
  constructor(code, message) {
    super(message || code);
    this.name = "ExactModuleError";
    this.code = code;
  }
}

function readViewportMetrics(hostWindow, hostNavigator) {
  const vk = hostNavigator?.virtualKeyboard;
  if (vk && vk.boundingRect && typeof vk.boundingRect.height === "number") {
    const heightPx = Math.max(0, Math.min(4096, Math.round(vk.boundingRect.height)));
    return { visible: heightPx > 0, heightPx, durationMs: 0 };
  }
  const vv = hostWindow?.visualViewport;
  if (vv && typeof hostWindow.innerHeight === "number" && typeof vv.height === "number") {
    const delta = Math.max(0, Math.round(hostWindow.innerHeight - vv.height));
    const heightPx = Math.min(4096, delta > 80 ? delta : 0);
    return { visible: heightPx > 0, heightPx, durationMs: 0 };
  }
  return { visible: false, heightPx: 0, durationMs: 0 };
}

export function createKeyboardAdapter(options = {}) {
  const hostWindow = options.window ?? (typeof window !== "undefined" ? window : null);
  const hostDocument = options.document ?? (typeof document !== "undefined" ? document : null);
  const hostNavigator =
    options.navigator ?? (typeof navigator !== "undefined" ? navigator : null);
  let destroyed = false;
  const cleanups = new Set();

  async function dismiss(_args = {}, callOptions = {}) {
    if (destroyed) {
      throw new ExactModuleError("Destroyed", "keyboard adapter has been destroyed");
    }
    if (callOptions.signal?.aborted) {
      throw new ExactModuleError("Cancelled", "keyboard dismiss aborted");
    }
    const vk = hostNavigator?.virtualKeyboard;
    if (vk && typeof vk.hide === "function") {
      try {
        vk.hide();
      } catch (_) {}
    }
    const active = hostDocument?.activeElement;
    if (active && typeof active.blur === "function") {
      active.blur();
    }
  }

  function subscribeMetrics(handler) {
    if (destroyed || typeof handler !== "function") {
      return () => {};
    }
    const emit = () => {
      if (!destroyed) {
        handler(readViewportMetrics(hostWindow, hostNavigator));
      }
    };
    const unsubs = [];
    const vk = hostNavigator?.virtualKeyboard;
    if (vk && typeof vk.addEventListener === "function") {
      vk.addEventListener("geometrychange", emit);
      unsubs.push(() => vk.removeEventListener("geometrychange", emit));
    }
    const vv = hostWindow?.visualViewport;
    if (vv && typeof vv.addEventListener === "function") {
      vv.addEventListener("resize", emit);
      unsubs.push(() => vv.removeEventListener("resize", emit));
    }
    const unsub = () => {
      for (const fn of unsubs) {
        try {
          fn();
        } catch (_) {}
      }
      cleanups.delete(unsub);
    };
    cleanups.add(unsub);
    return unsub;
  }

  function destroy() {
    destroyed = true;
    for (const unsub of [...cleanups]) {
      unsub();
    }
    cleanups.clear();
  }

  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    dismiss,
    subscribeMetrics,
    destroy,
  });
}

export async function dismiss(args = {}, options = {}) {
  const adapter = createKeyboardAdapter(options);
  try {
    return await adapter.dismiss(args, options);
  } finally {
    adapter.destroy();
  }
}
