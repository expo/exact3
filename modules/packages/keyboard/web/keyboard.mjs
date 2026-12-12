// Session-scoped Web adapter for `@exact/keyboard`
// (LLP 1172.008 E2/E3/E7/E12, LLP 1209.003 D1).
// Tracks `window.visualViewport` inset changes with display-frame coalescing, blurs the
// focused editable element inside the session's root on `dismiss()`, and removes every
// listener on `destroy()`.

export const PACKAGE_ID = "@exact/keyboard";
export const SLICE_NAME = "core";

function makeError(code, message) {
  const err = new Error(message);
  err.code = code;
  return err;
}

function computeMetrics(win) {
  const vv = win?.visualViewport;
  const innerHeight = Number(win?.innerHeight ?? 0);
  if (!vv || !Number.isFinite(innerHeight) || innerHeight <= 0) {
    return { visible: false, heightPx: 0, durationMs: 0 };
  }
  // Pinch zoom shrinks the visual viewport without covering the page.
  const scale = Math.max(1, vv.scale ?? 1);
  const height = Number(vv.height ?? innerHeight) * scale;
  // While zoomed, the viewport can pan independently of keyboard coverage.
  const offsetTop = scale > 1 ? 0 : Number(vv.offsetTop ?? 0);
  const inset = Math.min(4096, Math.round(innerHeight - height - offsetTop));
  // An inset under 80 px is address-bar movement, not a software keyboard.
  const visible = inset >= 80;
  return { visible, heightPx: visible ? inset : 0, durationMs: 0 };
}

/**
 * Creates a session-scoped `@exact/keyboard` web host adapter.
 *
 * `env.window` (or `env` itself) supplies `visualViewport` and the frame clock;
 * `env.root` is the session's own element, whose focused descendant `dismiss()` may
 * blur. Sessions can share a page, so there is no default: without a root, `dismiss()`
 * blurs nothing. `env.foreground()` answers whether the page is shown.
 */
export function createKeyboardSession(env = globalThis) {
  const win = env?.window ?? env;
  const root = env?.root ?? null;
  const doc = env?.document ?? root?.ownerDocument ?? win?.document ?? null;
  const vv = win?.visualViewport ?? null;
  // The frame clock is called as a method of the object that owns it: a browser's
  // `requestAnimationFrame` throws `Illegal invocation` when detached from `window`.
  const rafHost = typeof win?.requestAnimationFrame === "function" ? win : env;
  const hasRaf = typeof rafHost?.requestAnimationFrame === "function";

  let destroyed = false;
  let latestMetrics = computeMetrics(win);
  let pendingMetrics = null;
  let frameHandle = null;
  let accessoryItems = [];
  const subscribers = new Set();

  function ensureAlive() {
    if (destroyed) {
      throw makeError("SESSION_DESTROYED", `${PACKAGE_ID} session is destroyed`);
    }
  }

  function flushFrame() {
    frameHandle = null;
    if (destroyed || !pendingMetrics) return;
    const m = pendingMetrics;
    pendingMetrics = null;
    latestMetrics = { ...m };
    for (const fn of subscribers) {
      fn({ ...m });
    }
  }

  function scheduleMetrics(metrics) {
    if (destroyed) return;
    pendingMetrics = { ...metrics };
    if (frameHandle !== null) return;
    if (hasRaf) {
      frameHandle = rafHost.requestAnimationFrame(flushFrame);
    } else {
      flushFrame();
    }
  }

  function cancelFrame() {
    if (frameHandle !== null && typeof rafHost?.cancelAnimationFrame === "function") {
      rafHost.cancelAnimationFrame(frameHandle);
    }
    frameHandle = null;
  }

  const onViewportChange = () => {
    scheduleMetrics(computeMetrics(win));
  };

  if (typeof vv?.addEventListener === "function") {
    vv.addEventListener("resize", onViewportChange);
    vv.addEventListener("scroll", onViewportChange);
  }

  return {
    packageId: PACKAGE_ID,
    sliceName: SLICE_NAME,

    /** Blurs the focused element only when it lies inside this session's root. */
    async dismiss(ctx = {}) {
      ensureAlive();
      const foreground =
        typeof ctx.foreground === "boolean" ? ctx.foreground : env?.foreground?.() === true;
      if (!foreground) {
        throw makeError("FOREGROUND_REQUIRED", "dismiss requires foreground session state");
      }
      const active = doc?.activeElement ?? null;
      const owned =
        active !== null &&
        active !== root &&
        typeof root?.contains === "function" &&
        root.contains(active);
      if (!owned || typeof active.blur !== "function") return;
      active.blur();
      scheduleMetrics({ visible: false, heightPx: 0, durationMs: 0 });
    },

    getMetrics() {
      ensureAlive();
      return { ...latestMetrics };
    },

    setAccessoryItems(items) {
      ensureAlive();
      accessoryItems = Array.from(items, String);
    },

    getAccessoryItems() {
      ensureAlive();
      return [...accessoryItems];
    },

    subscribeMetrics(handler) {
      ensureAlive();
      subscribers.add(handler);
      return () => subscribers.delete(handler);
    },

    destroy() {
      if (destroyed) return;
      destroyed = true;
      pendingMetrics = null;
      accessoryItems = [];
      cancelFrame();
      subscribers.clear();
      if (typeof vv?.removeEventListener === "function") {
        vv.removeEventListener("resize", onViewportChange);
        vv.removeEventListener("scroll", onViewportChange);
      }
    },

    isDestroyed() {
      return destroyed;
    },
  };
}

/**
 * The web host's entry point (`host/web-js/modules.js`): a session over the page's
 * viewport whose `dismiss()` blurs only inside the session's root, `context.root` (or
 * `context.container`). `host` is the page's globals.
 */
export function implementation(context, host = globalThis) {
  const root = context?.root ?? context?.container ?? null;
  return createKeyboardSession({
    window: host,
    document: root?.ownerDocument ?? host.document,
    root,
    foreground: () => context?.foreground?.() === true,
  });
}
