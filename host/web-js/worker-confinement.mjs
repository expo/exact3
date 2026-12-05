// Dedicated scrubbed Web Worker confinement bootstrap (LLP 1209.001 D1/D2).
// Captures ONLY the mediated host door channel before scrubbing ambient globals,
// freezing intrinsic prototypes, and installing E14-permitted wrappers per mode.

export const SCRUBBED_AMBIENT_GLOBALS = Object.freeze([
  'fetch',
  'WebSocket',
  'EventSource',
  'XMLHttpRequest',
  'indexedDB',
  'caches',
  'importScripts',
  'process',
  'eval',
  'Function',
]);

function extractOrigin(url) {
  try {
    const parsed = new URL(url);
    if (!['https:', 'http:', 'wss:', 'ws:'].includes(parsed.protocol)) return null;
    return parsed.origin;
  } catch {
    return null;
  }
}

function freezeIntrinsic(proto) {
  if (proto && typeof proto === 'object') {
    try { Object.freeze(proto); } catch {}
  }
}

/**
 * Scrubs an isolated worker-like global object and installs ONLY E14-allowed bindings
 * for `mode` (`'stateless' | 'actor' | 'build-bake' | 'verify'`).
 */
export function createConfinedWorkerScope(rawGlobal, hostDoor, options = {}) {
  const mode = options.mode ?? 'stateless';
  const actorContext = mode === 'actor' || (mode === 'verify' && Boolean(options.actor));
  const allowedOrigins = new Set(options.allowedOrigins ?? []);
  const allowBuffer = Boolean(options.allowBuffer);
  const freezePrototypes = options.freezePrototypes !== false;

  // Capture mediated door before scrubbing rawGlobal.
  const door = Object.freeze({
    fetch: hostDoor?.fetch ?? null,
    log: hostDoor?.log ?? null,
    scheduleTimer: hostDoor?.scheduleTimer ?? null,
    cancelTimer: hostDoor?.cancelTimer ?? null,
    postSlab: hostDoor?.postSlab ?? null,
  });

  // Scrub ambient network, storage, eval, and Node process globals fail-closed.
  // In actor mode, `fetch` is replaced immediately below with the grant-checked mediated door.
  for (const name of SCRUBBED_AMBIENT_GLOBALS) {
    if (actorContext && name === 'fetch') continue;
    Object.defineProperty(rawGlobal, name, {
      value: undefined,
      writable: false,
      enumerable: false,
      configurable: false,
    });
  }

  // Scrub navigator.sendBeacon if present on a provided navigator object.
  if (rawGlobal.navigator && typeof rawGlobal.navigator === 'object') {
    Object.defineProperty(rawGlobal, 'navigator', {
      value: Object.freeze({language: rawGlobal.navigator.language ?? 'en-US'}),
      writable: false,
      enumerable: false,
      configurable: false,
    });
  }

  if (!allowBuffer) {
    Object.defineProperty(rawGlobal, 'Buffer', {
      value: undefined,
      writable: false,
      enumerable: false,
      configurable: false,
    });
  }

  // Build-bake mode taints and refuses non-deterministic entropy/clock doors.
  let buildTainted = false;
  const markTaint = name => {
    buildTainted = true;
    if (mode === 'build-bake') {
      throw new Error(`[js:forbidden-global] render=build tainted by ${name}`);
    }
  };

  if (mode === 'build-bake') {
    Object.defineProperty(rawGlobal, 'crypto', {
      value: Object.freeze({
        getRandomValues() { markTaint('crypto.getRandomValues'); },
        randomUUID() { markTaint('crypto.randomUUID'); },
        subtle: rawGlobal.crypto?.subtle,
      }),
      writable: false,
      configurable: false,
    });
  }

  // Actor-only grant-checked fetch & timers (absent in stateless and build-bake modes).
  if (actorContext) {
    const mediatedFetch = async (input, init) => {
      const url = typeof input === 'string' ? input : String(input?.url ?? input);
      const origin = extractOrigin(url);
      if (!origin || !allowedOrigins.has(origin)) {
        throw new Error(`[js:forbidden-global] fetch denied for undeclared origin: ${origin ?? url}`);
      }
      if (typeof door.fetch !== 'function') {
        throw new Error('[js:unavailable] mediated fetch door not attached');
      }
      return door.fetch(url, init);
    };
    Object.defineProperty(rawGlobal, 'fetch', {
      value: mediatedFetch,
      writable: false,
      configurable: false,
    });
    if (typeof door.scheduleTimer === 'function') {
      Object.defineProperty(rawGlobal, 'setTimeout', {
        value: (fn, delay) => door.scheduleTimer(fn, delay, false),
        writable: false,
        configurable: false,
      });
      Object.defineProperty(rawGlobal, 'clearTimeout', {
        value: id => door.cancelTimer?.(id),
        writable: false,
        configurable: false,
      });
    }
  } else {
    for (const timer of ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval']) {
      Object.defineProperty(rawGlobal, timer, {
        value: undefined,
        writable: false,
        configurable: false,
      });
    }
  }

  if (freezePrototypes && rawGlobal.Object?.prototype) {
    freezeIntrinsic(rawGlobal.Object.prototype);
    freezeIntrinsic(rawGlobal.Array?.prototype);
    freezeIntrinsic(rawGlobal.Uint8Array?.prototype);
    freezeIntrinsic(rawGlobal.ArrayBuffer?.prototype);
  }

  return Object.freeze({
    mode,
    actorContext,
    isBuildTainted: () => buildTainted,
    postSlab(slabBytes) {
      if (!(slabBytes instanceof Uint8Array)) {
        throw new TypeError('postSlab requires a Uint8Array IBSL v1 frame');
      }
      if (typeof door.postSlab !== 'function') {
        throw new Error('[js:unavailable] slab channel not attached');
      }
      const copy = new Uint8Array(slabBytes);
      door.postSlab(copy, [copy.buffer]);
    },
  });
}
