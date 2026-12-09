// Deterministic + real wall-clock timer/rAF/fetch host shims for running
// upstream React 19 + react-reconciler + RN 0.89 RNTester inside ibex3.

if (typeof globalThis.global === "undefined") {
  globalThis.global = globalThis;
}
if (typeof globalThis.window === "undefined") {
  globalThis.window = globalThis;
}
if (typeof globalThis.self === "undefined") {
  globalThis.self = globalThis;
}
if (typeof globalThis.__DEV__ === "undefined") {
  globalThis.__DEV__ = false;
}

let virtualNowMs = Date.now();
let nextTimerId = 1;
const activeTimers = new Map(); // id -> { cb, dueMs, intervalMs, isRaf }
const nativeCallbacks = new Map(); // cbId -> fn
let nextCallbackId = 1;

export function __exactRegisterCallback(fn) {
  const id = nextCallbackId++;
  if (typeof fn === "function") {
    nativeCallbacks.set(id, fn);
  }
  return id;
}

export function __exactInvokeCallback(id, payloadJson) {
  const fn = nativeCallbacks.get(id);
  if (!fn) return false;
  nativeCallbacks.delete(id);
  let parsed = payloadJson;
  if (typeof payloadJson === "string" && payloadJson.length > 0) {
    try {
      parsed = JSON.parse(payloadJson);
    } catch (_e) {
      parsed = payloadJson;
    }
  }
  fn(parsed);
  return true;
}

export function __exactHasPendingTimers() {
  return activeTimers.size > 0;
}

export function __exactTick(nowMs) {
  const now = typeof nowMs === "number" && Number.isFinite(nowMs) ? nowMs : Date.now();
  if (now > virtualNowMs) {
    virtualNowMs = now;
  }
  if (activeTimers.size === 0) return 0;

  const due = [];
  for (const [id, entry] of activeTimers.entries()) {
    if (entry.dueMs <= virtualNowMs) {
      due.push([id, entry]);
    }
  }
  if (due.length === 0) return 0;

  for (let i = 0; i < due.length; i++) {
    const [id, entry] = due[i];
    if (!activeTimers.has(id)) continue;
    if (entry.intervalMs != null && entry.intervalMs > 0) {
      entry.dueMs = virtualNowMs + entry.intervalMs;
    } else {
      activeTimers.delete(id);
    }
    try {
      entry.cb(virtualNowMs);
    } catch (_e) {}
  }
  return due.length;
}

if (typeof globalThis.performance === "undefined") {
  globalThis.performance = {
    now: () => virtualNowMs,
    mark: () => {},
    measure: () => {},
    getEntries: () => [],
    getEntriesByName: () => [],
    getEntriesByType: () => [],
  };
}

if (typeof globalThis.PerformanceObserver === "undefined") {
  globalThis.PerformanceObserver = class PerformanceObserver {
    static supportedEntryTypes = [];
    constructor(_cb) {}
    observe() {}
    disconnect() {}
    takeRecords() {
      return [];
    }
  };
}

if (typeof globalThis.queueMicrotask !== "function") {
  globalThis.queueMicrotask = (cb) => {
    Promise.resolve().then(cb);
  };
}

if (typeof globalThis.setImmediate !== "function") {
  globalThis.setImmediate = (cb) => {
    Promise.resolve().then(cb);
    return 0;
  };
}

if (typeof globalThis.clearImmediate !== "function") {
  globalThis.clearImmediate = () => {};
}

if (typeof globalThis.requestAnimationFrame !== "function") {
  globalThis.requestAnimationFrame = (cb) => {
    const id = nextTimerId++;
    activeTimers.set(id, {
      cb,
      dueMs: virtualNowMs + 16,
      intervalMs: null,
      isRaf: true,
    });
    return id;
  };
}

if (typeof globalThis.cancelAnimationFrame !== "function") {
  globalThis.cancelAnimationFrame = (id) => {
    activeTimers.delete(id);
  };
}

if (typeof globalThis.setTimeout !== "function") {
  globalThis.setTimeout = (cb, ms = 0, ...args) => {
    const delay = Math.max(0, Number(ms) || 0);
    // Zero-delay timers used by React/scheduler keep microtask responsiveness on headless hosts;
    // positive timers (>= 1ms) run on the wall-clock tick queue driven by CADisplayLink.
    if (delay === 0) {
      const id = nextTimerId++;
      let cancelled = false;
      activeTimers.set(id, {
        cb: () => { cancelled = true; },
        dueMs: Number.POSITIVE_INFINITY,
        intervalMs: null,
        isRaf: false,
      });
      Promise.resolve().then(() => {
        if (!cancelled && activeTimers.has(id)) {
          activeTimers.delete(id);
          try {
            cb(...args);
          } catch (_e) {}
        }
      });
      return id;
    }
    const id = nextTimerId++;
    activeTimers.set(id, {
      cb: () => cb(...args),
      dueMs: virtualNowMs + delay,
      intervalMs: null,
      isRaf: false,
    });
    return id;
  };
}

if (typeof globalThis.clearTimeout !== "function") {
  globalThis.clearTimeout = (id) => {
    activeTimers.delete(id);
  };
}

if (typeof globalThis.setInterval !== "function") {
  globalThis.setInterval = (cb, ms = 16, ...args) => {
    const interval = Math.max(16, Number(ms) || 16);
    const id = nextTimerId++;
    activeTimers.set(id, {
      cb: () => cb(...args),
      dueMs: virtualNowMs + interval,
      intervalMs: interval,
      isRaf: false,
    });
    return id;
  };
}

if (typeof globalThis.clearInterval !== "function") {
  globalThis.clearInterval = (id) => {
    activeTimers.delete(id);
  };
}

if (typeof globalThis.fetch !== "function") {
  globalThis.fetch = (input, init = {}) =>
    new Promise((resolve, reject) => {
      if (typeof __exact_native_cmd !== "function") {
        reject(new Error("fetch unavailable without host"));
        return;
      }
      const isReq = input && typeof input === "object" && typeof input.url === "string";
      const reqUrl = isReq ? input.url : String(input);
      const reqMethod = (init && init.method) || (isReq && input.method) || "GET";
      const rawHeaders = (init && init.headers) || (isReq && input.headers) || null;
      const headersObj = {};
      if (rawHeaders) {
        if (typeof rawHeaders.forEach === "function") {
          rawHeaders.forEach((v, k) => {
            headersObj[String(k)] = String(v);
          });
        } else if (Array.isArray(rawHeaders)) {
          for (const pair of rawHeaders) {
            if (pair && pair.length >= 2) headersObj[String(pair[0])] = String(pair[1]);
          }
        } else if (typeof rawHeaders === "object") {
          for (const k of Object.keys(rawHeaders)) {
            if (rawHeaders[k] !== undefined) headersObj[k] = String(rawHeaders[k]);
          }
        }
      }
      const rawBody = (init && init.body !== undefined) ? init.body : (isReq ? input.body : undefined);
      const bodyStr =
        rawBody == null
          ? undefined
          : typeof rawBody === "string"
            ? rawBody
            : String(rawBody);
      const cbId = __exactRegisterCallback((res) => {
        if (!res || res.error) {
          reject(new Error((res && res.error) || "Network error"));
          return;
        }
        const body = String(res.body || "");
        const status = res.status || 200;
        const hdrs =
          typeof globalThis.Headers === "function"
            ? new globalThis.Headers(res.headers || {})
            : {
                get(name) {
                  const map = res.headers || {};
                  return map[String(name).toLowerCase()] ?? map[name] ?? null;
                },
                has(name) {
                  return this.get(name) !== null;
                },
              };
        const makeResp = () => ({
          ok: status >= 200 && status < 300,
          status,
          statusText: res.statusText || (status === 200 ? "OK" : ""),
          url: reqUrl,
          headers: hdrs,
          text: () => Promise.resolve(body),
          json: () => Promise.resolve(JSON.parse(body || "{}")),
          arrayBuffer: () => {
            const bytes =
              typeof globalThis.TextEncoder === "function"
                ? new globalThis.TextEncoder().encode(body)
                : new Uint8Array(Array.from(body, (ch) => ch.charCodeAt(0) & 0xff));
            return Promise.resolve(bytes.buffer);
          },
          bytes: () => {
            const bytes =
              typeof globalThis.TextEncoder === "function"
                ? new globalThis.TextEncoder().encode(body)
                : new Uint8Array(Array.from(body, (ch) => ch.charCodeAt(0) & 0xff));
            return Promise.resolve(bytes);
          },
          clone: () => makeResp(),
        });
        resolve(makeResp());
      });
      __exact_native_cmd(
        JSON.stringify({
          cmd: "fetch",
          url: reqUrl,
          method: reqMethod,
          headers: headersObj,
          body: bodyStr,
          cbId,
        })
      );
    });
}

if (typeof globalThis.console === "undefined") {
  const log = (...args) => {
    if (typeof __exact_log === "function") {
      __exact_log(args.map((a) => (typeof a === "string" ? a : String(a))).join(" "));
    }
  };
  globalThis.console = { log, info: log, warn: log, error: log, debug: log };
}
