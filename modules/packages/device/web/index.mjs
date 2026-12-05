// @exact/device real Web host adapter (LLP 1210.005 D2/D4, P12, P14).
// Reads Navigator hardware/OS metadata and Network Information / online state with coalesced listeners.

export const PACKAGE_ID = "@exact/device";
export const LINK_SYMBOLS = Object.freeze(["exact_device_core"]);
export const NETWORK_SETTLE_BOUND_MS = 500;

export class ExactModuleError extends Error {
  constructor(code, message) {
    super(message || code);
    this.name = "ExactModuleError";
    this.code = code;
  }
}

function classifyConnection(nav) {
  if (nav && nav.onLine === false) {
    return { connection: "none", isInternetReachable: false, saveData: Boolean(nav.connection?.saveData) };
  }
  const conn = nav && nav.connection ? nav.connection : null;
  const rawType = String(conn?.type || conn?.effectiveType || "").toLowerCase();
  let connection = "unknown";
  if (rawType === "wifi") {
    connection = "wifi";
  } else if (rawType === "ethernet") {
    connection = "ethernet";
  } else if (
    rawType === "cellular" ||
    rawType === "4g" ||
    rawType === "3g" ||
    rawType === "2g" ||
    rawType === "slow-2g"
  ) {
    connection = "cellular";
  } else if (rawType === "none") {
    connection = "none";
  } else if (nav && nav.onLine === true) {
    connection = "wifi";
  }
  return {
    connection,
    isInternetReachable: nav && typeof nav.onLine === "boolean" ? nav.onLine : null,
    saveData: Boolean(conn?.saveData),
  };
}

function detectArch(nav) {
  const ua = String(nav?.userAgent || "").toLowerCase();
  if (ua.includes("arm64") || ua.includes("aarch64") || ua.includes("apple silicon")) {
    return "arm64";
  }
  if (ua.includes("x86_64") || ua.includes("x64") || ua.includes("win64") || ua.includes("amd64")) {
    return "x86_64";
  }
  return "wasm32";
}

export function createDeviceAdapter(options = {}) {
  const hostNavigator =
    options.navigator ?? (typeof navigator !== "undefined" ? navigator : null);
  const hostWindow = options.window ?? (typeof window !== "undefined" ? window : null);
  let destroyed = false;
  const listeners = new Set();

  function checkReady(signal) {
    if (destroyed) {
      throw new ExactModuleError("Destroyed", "device adapter has been destroyed");
    }
    if (signal?.aborted) {
      throw new ExactModuleError("Cancelled", "device operation aborted");
    }
  }

  async function getInfo(_args = {}, callOptions = {}) {
    checkReady(callOptions.signal);
    const cpus = Number(hostNavigator?.hardwareConcurrency);
    return {
      os: "web",
      arch: detectArch(hostNavigator),
      logicalCpus: Number.isFinite(cpus) && cpus >= 1 ? Math.floor(cpus) : 1,
    };
  }

  async function getNetwork(_args = {}, callOptions = {}) {
    checkReady(callOptions.signal);
    return classifyConnection(hostNavigator);
  }

  function subscribeNetworkChanges(handler) {
    if (destroyed || typeof handler !== "function") {
      return () => {};
    }
    const emit = () => {
      if (!destroyed) {
        handler(classifyConnection(hostNavigator));
      }
    };
    const cleanup = [];
    if (hostWindow && typeof hostWindow.addEventListener === "function") {
      hostWindow.addEventListener("online", emit);
      hostWindow.addEventListener("offline", emit);
      cleanup.push(() => {
        hostWindow.removeEventListener("online", emit);
        hostWindow.removeEventListener("offline", emit);
      });
    }
    const conn = hostNavigator?.connection;
    if (conn && typeof conn.addEventListener === "function") {
      conn.addEventListener("change", emit);
      cleanup.push(() => conn.removeEventListener("change", emit));
    }
    const unsub = () => {
      for (const fn of cleanup) {
        try {
          fn();
        } catch (_) {}
      }
      listeners.delete(unsub);
    };
    listeners.add(unsub);
    return unsub;
  }

  function destroy() {
    destroyed = true;
    for (const unsub of [...listeners]) {
      unsub();
    }
    listeners.clear();
  }

  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    getInfo,
    getNetwork,
    subscribeNetworkChanges,
    destroy,
  });
}

export async function getInfo(args = {}, options = {}) {
  const adapter = createDeviceAdapter(options);
  try {
    return await adapter.getInfo(args, options);
  } finally {
    adapter.destroy();
  }
}

export async function getNetwork(args = {}, options = {}) {
  const adapter = createDeviceAdapter(options);
  try {
    return await adapter.getNetwork(args, options);
  } finally {
    adapter.destroy();
  }
}
