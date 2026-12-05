// @exact/webview real Web host adapter (LLP 1210.005 D2/D4, P12, P14).
// Manages sandboxed <iframe> embeds and per-app persistent partition metadata with zero globals.

export const PACKAGE_ID = "@exact/webview";
export const LINK_SYMBOLS = Object.freeze([
  "exact_pkg_webview_embed",
  "exact_pkg_webview_partitioned",
]);

const PARTITION_RE = /^[A-Za-z0-9._-]{1,128}$/;

export class ExactModuleError extends Error {
  constructor(code, message) {
    super(message || code);
    this.name = "ExactModuleError";
    this.code = code;
  }
}

function validatePartitionId(id) {
  if (typeof id !== "string" || !PARTITION_RE.test(id) || id.includes("..")) {
    throw new ExactModuleError("InvalidIdentifier", `invalid partitionId: ${String(id)}`);
  }
}

export function createWebviewAdapter(options = {}) {
  const appId = typeof options.appId === "string" && options.appId ? options.appId : "default";
  const storageKey = `exact:webview:partitions:${appId}`;
  const hostStorage =
    options.storage ?? (typeof localStorage !== "undefined" ? localStorage : null);
  const hostDocument = options.document ?? (typeof document !== "undefined" ? document : null);
  let destroyed = false;
  const fallbackPartitions = new Set();
  const mountedViews = new Map();
  let nextViewId = 1;

  function checkReady(signal) {
    if (destroyed) {
      throw new ExactModuleError("Destroyed", "webview adapter has been destroyed");
    }
    if (signal?.aborted) {
      throw new ExactModuleError("Cancelled", "webview operation aborted");
    }
  }

  function loadPartitionSet() {
    if (!hostStorage) {
      return new Set(fallbackPartitions);
    }
    try {
      const raw = hostStorage.getItem(storageKey);
      const parsed = raw ? JSON.parse(raw) : [];
      return new Set(Array.isArray(parsed) ? parsed.filter((x) => typeof x === "string") : []);
    } catch (_) {
      return new Set(fallbackPartitions);
    }
  }

  function savePartitionSet(set) {
    fallbackPartitions.clear();
    for (const id of set) {
      fallbackPartitions.add(id);
    }
    if (hostStorage) {
      try {
        hostStorage.setItem(storageKey, JSON.stringify([...set].sort()));
      } catch (_) {}
    }
  }

  async function listPartitions(_args = {}, callOptions = {}) {
    checkReady(callOptions.signal);
    const ids = [...loadPartitionSet()].sort();
    return ids.map((partitionId) => ({ partitionId }));
  }

  async function deletePartition(args = {}, callOptions = {}) {
    checkReady(callOptions.signal);
    const partitionId = args?.partitionId;
    if (args?.ephemeral === true) {
      throw new ExactModuleError(
        "EphemeralAdminRefused",
        "cannot administer an ephemeral partition",
      );
    }
    validatePartitionId(partitionId);
    const set = loadPartitionSet();
    set.delete(partitionId);
    savePartitionSet(set);
  }

  function createEmbeddedFrame(src, partition = null) {
    checkReady(null);
    if (partition !== null && partition !== undefined) {
      validatePartitionId(partition);
      const set = loadPartitionSet();
      set.add(partition);
      savePartitionSet(set);
    }
    const id = nextViewId++;
    let iframe = null;
    if (hostDocument && typeof hostDocument.createElement === "function") {
      iframe = hostDocument.createElement("iframe");
      iframe.setAttribute("sandbox", "allow-scripts allow-forms allow-same-origin");
      iframe.setAttribute("referrerpolicy", "no-referrer");
      iframe.src = String(src || "about:blank");
    }
    mountedViews.set(id, { iframe, partition, src: String(src || "about:blank") });
    return { viewId: id, iframe };
  }

  function applyViewCommand(viewId, commandName, payload = {}) {
    checkReady(null);
    const entry = mountedViews.get(viewId);
    if (!entry) {
      throw new ExactModuleError("UnknownHandle", `unknown WebView handle ${viewId}`);
    }
    if (commandName === "navigate") {
      const url = String(payload.url || "");
      entry.src = url;
      if (entry.iframe) {
        entry.iframe.src = url;
      }
    } else if (commandName === "postMessage") {
      const targetOrigin = String(payload.targetOrigin || "");
      if (entry.iframe?.contentWindow && targetOrigin) {
        entry.iframe.contentWindow.postMessage(
          { channel: payload.channel, payload: payload.payload ?? null },
          targetOrigin,
        );
      }
    } else {
      throw new ExactModuleError("InvalidArgument", `unknown view command ${commandName}`);
    }
  }

  function destroy() {
    destroyed = true;
    for (const entry of mountedViews.values()) {
      try {
        entry.iframe?.remove?.();
      } catch (_) {}
    }
    mountedViews.clear();
  }

  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    listPartitions,
    deletePartition,
    createEmbeddedFrame,
    applyViewCommand,
    destroy,
  });
}

export async function listPartitions(args = {}, options = {}) {
  const adapter = createWebviewAdapter(options);
  try {
    return await adapter.listPartitions(args, options);
  } finally {
    adapter.destroy();
  }
}

export async function deletePartition(args = {}, options = {}) {
  const adapter = createWebviewAdapter(options);
  try {
    return await adapter.deletePartition(args, options);
  } finally {
    adapter.destroy();
  }
}
