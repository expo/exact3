// @exact/background real Web host adapter (LLP 1210.005 D2/D4, P12, P14).
// Uses ServiceWorker PeriodicSync / BackgroundFetch with fetch() transfer fallback and zero globals.

export const PACKAGE_ID = "@exact/background";
export const LINK_SYMBOLS = Object.freeze([
  "exact_background_sync",
  "exact_background_transfer",
]);
export const MIN_SYNC_INTERVAL_MS = 15000;

export class ExactModuleError extends Error {
  constructor(code, message) {
    super(message || code);
    this.name = "ExactModuleError";
    this.code = code;
  }
}

function parseHttpOrigin(raw) {
  let parsed;
  try {
    parsed = new URL(String(raw || ""));
  } catch (_) {
    throw new ExactModuleError("REDIRECT_DENIED", `invalid transfer url: ${String(raw)}`);
  }
  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
    throw new ExactModuleError("REDIRECT_DENIED", `unsupported scheme ${parsed.protocol}`);
  }
  return parsed.origin;
}

export function createBackgroundAdapter(options = {}) {
  const hostNavigator =
    options.navigator ?? (typeof navigator !== "undefined" ? navigator : null);
  const hostFetch = options.fetch ?? (typeof fetch !== "undefined" ? fetch : null);
  const allowedOrigins = Array.isArray(options.allowedOrigins)
    ? new Set(options.allowedOrigins)
    : null;
  let destroyed = false;
  const syncTasks = new Map();
  const completedTransfers = new Map();
  const inFlightControllers = new Set();

  function checkReady(signal) {
    if (destroyed) {
      throw new ExactModuleError("Destroyed", "background adapter has been destroyed");
    }
    if (signal?.aborted) {
      throw new ExactModuleError("Cancelled", "background operation aborted");
    }
  }

  async function registerSync(args = {}, callOptions = {}) {
    checkReady(callOptions.signal);
    const taskId = String(args?.taskId || "").trim();
    const minIntervalMs = Number(args?.minIntervalMs ?? MIN_SYNC_INTERVAL_MS);
    if (!taskId || taskId.length > 128) {
      throw new ExactModuleError("INVALID_CONSTRAINT", "taskId must be 1..128 bytes");
    }
    if (!Number.isFinite(minIntervalMs) || minIntervalMs < MIN_SYNC_INTERVAL_MS) {
      throw new ExactModuleError(
        "INVALID_CONSTRAINT",
        `minIntervalMs must be >= ${MIN_SYNC_INTERVAL_MS}`,
      );
    }
    const sw = hostNavigator?.serviceWorker;
    if (sw && sw.ready) {
      try {
        const reg = await sw.ready;
        if (reg?.periodicSync && typeof reg.periodicSync.register === "function") {
          await reg.periodicSync.register(taskId, { minInterval: minIntervalMs });
        }
      } catch (_) {}
    }
    syncTasks.set(taskId, {
      taskId,
      minIntervalMs,
      unmetered: Boolean(args?.unmetered),
      charging: Boolean(args?.charging),
    });
    return true;
  }

  async function unregisterSync(args = {}, callOptions = {}) {
    checkReady(callOptions.signal);
    const taskId = String(args?.taskId || "").trim();
    const existed = syncTasks.delete(taskId);
    const sw = hostNavigator?.serviceWorker;
    if (sw && sw.ready) {
      try {
        const reg = await sw.ready;
        if (reg?.periodicSync && typeof reg.periodicSync.unregister === "function") {
          await reg.periodicSync.unregister(taskId);
        }
      } catch (_) {}
    }
    return existed;
  }

  async function enqueueTransfer(args = {}, callOptions = {}) {
    checkReady(callOptions.signal);
    const transferId = String(args?.transferId || "").trim();
    const url = String(args?.url || "").trim();
    if (!transferId || transferId.length > 128) {
      throw new ExactModuleError("TRANSFER_FAILED", "transferId must be 1..128 bytes");
    }
    if (completedTransfers.has(transferId)) {
      return completedTransfers.get(transferId);
    }
    const origin = parseHttpOrigin(url);
    if (allowedOrigins && !allowedOrigins.has(origin)) {
      throw new ExactModuleError("REDIRECT_DENIED", `origin ${origin} not granted for net.fetch`);
    }
    if (typeof hostFetch !== "function") {
      throw new ExactModuleError("TRANSFER_FAILED", "fetch API is unavailable");
    }
    const ac = new AbortController();
    inFlightControllers.add(ac);
    const onAbort = () => ac.abort();
    callOptions.signal?.addEventListener?.("abort", onAbort, { once: true });
    try {
      const response = await hostFetch(url, { signal: ac.signal, redirect: "manual" });
      if (response.type === "opaqueredirect" || (response.status >= 300 && response.status < 400)) {
        const loc = response.headers?.get?.("location");
        if (!loc) {
          throw new ExactModuleError("REDIRECT_DENIED", "unverified background transfer redirect");
        }
        const hopOrigin = parseHttpOrigin(new URL(loc, url).toString());
        if (allowedOrigins && !allowedOrigins.has(hopOrigin)) {
          throw new ExactModuleError("REDIRECT_DENIED", `redirect origin ${hopOrigin} denied`);
        }
      }
      if (!response.ok) {
        throw new ExactModuleError("TRANSFER_FAILED", `HTTP ${response.status}`);
      }
      const buf = await response.arrayBuffer();
      const receipt = { transferId, bytesTransferred: buf.byteLength };
      completedTransfers.set(transferId, receipt);
      return receipt;
    } catch (err) {
      if (err instanceof ExactModuleError) {
        throw err;
      }
      if (ac.signal.aborted) {
        throw new ExactModuleError("Cancelled", "background transfer cancelled");
      }
      throw new ExactModuleError("TRANSFER_FAILED", err?.message || "transfer failed");
    } finally {
      callOptions.signal?.removeEventListener?.("abort", onAbort);
      inFlightControllers.delete(ac);
    }
  }

  function destroy() {
    destroyed = true;
    for (const ac of inFlightControllers) {
      try {
        ac.abort();
      } catch (_) {}
    }
    inFlightControllers.clear();
    syncTasks.clear();
  }

  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    registerSync,
    unregisterSync,
    enqueueTransfer,
    destroy,
  });
}

export async function registerSync(args = {}, options = {}) {
  const adapter = createBackgroundAdapter(options);
  try {
    return await adapter.registerSync(args, options);
  } finally {
    adapter.destroy();
  }
}

export async function unregisterSync(args = {}, options = {}) {
  const adapter = createBackgroundAdapter(options);
  try {
    return await adapter.unregisterSync(args, options);
  } finally {
    adapter.destroy();
  }
}

export async function enqueueTransfer(args = {}, options = {}) {
  const adapter = createBackgroundAdapter(options);
  try {
    return await adapter.enqueueTransfer(args, options);
  } finally {
    adapter.destroy();
  }
}
