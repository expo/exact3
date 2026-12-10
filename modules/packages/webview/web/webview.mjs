// `@exact/webview` Web ES module (LLP 1209.003 D1 table row 8, LLP 1172.008.000 §3.1).
// Embeds pages inside a strictly sandboxed `<iframe>` with URL allowlist enforcement;
// `webview.partition.admin` operations return an explicit schema-declared refusal on Web.

export const PACKAGE_ID = "@exact/webview";
export const TARGET = "web";
// No `allow-same-origin` by default: with `allow-scripts`, a same-origin frame could
// remove its own sandbox.
export const DEFAULT_SANDBOX = "allow-scripts allow-forms";
// The schema's declared refusal of the `partitioned` slice on Web, verbatim.
export const PARTITION_ADMIN_REFUSAL =
  "Web sandboxed iframes expose no persistent storage partitions or partition administration (LLP 1209.003 D1).";

const FORBIDDEN_SANDBOX_TOKENS = new Set([
  "allow-top-navigation",
  "allow-top-navigation-by-user-activation",
  "allow-popups-to-escape-sandbox",
]);

export class DeclaredRefusalError extends Error {
  constructor(operation) {
    super(
      `${PACKAGE_ID}.${operation} refused on ${TARGET}: ${PARTITION_ADMIN_REFUSAL} Fix: guard partition administration calls on Web.`,
    );
    this.name = "DeclaredRefusalError";
    this.code = "declared.refusal";
    this.packageId = PACKAGE_ID;
    this.capability = "webview.partition.admin";
    this.operation = operation;
    this.reason = PARTITION_ADMIN_REFUSAL;
  }
}

export function validateNavigationUrl(raw, { allowedOrigins = [], allowHttpsOnly = true } = {}) {
  if (typeof raw !== "string" || raw.trim().length === 0 || raw.length > 4096) {
    throw new Error("navigation blocked: URL must be 1..=4096 characters");
  }
  const trimmed = raw.trim();
  if (/[\x00-\x1f\x7f\\\s]/.test(trimmed)) {
    throw new Error("navigation blocked: URL contains whitespace, backslashes, or control characters");
  }
  let parsed;
  try {
    parsed = new URL(trimmed);
  } catch {
    throw new Error("navigation blocked: malformed URL");
  }
  const scheme = parsed.protocol.replace(/:$/, "").toLowerCase();
  if (allowHttpsOnly && scheme !== "https") {
    throw new Error(`navigation blocked: scheme ${scheme} refused; require https`);
  }
  if (scheme !== "https" && scheme !== "http") {
    throw new Error(`navigation blocked: forbidden scheme ${scheme}`);
  }
  if (parsed.username || parsed.password) {
    throw new Error("navigation blocked: embedded credentials forbidden");
  }
  const normalized = new Set(allowedOrigins.map((o) => o.toLowerCase()));
  if (!normalized.has(parsed.origin.toLowerCase())) {
    throw new Error(`navigation blocked: origin ${parsed.origin} outside allowlist`);
  }
  return parsed.toString();
}

const ASCII_WS = /^[\t\n\f\r ]+|[\t\n\f\r ]+$/g;
const ASCII_WS_SPLIT = /[\t\n\f\r ]+/;

function normalizeSandboxTokens(sandbox = DEFAULT_SANDBOX) {
  if (typeof sandbox !== "string") {
    throw new Error("unsafe iframe sandbox attribute: expected a string");
  }
  const trimmed = sandbox.replace(ASCII_WS, "");
  if (trimmed.length === 0) {
    return [];
  }
  const tokens = trimmed
    .split(ASCII_WS_SPLIT)
    .map((t) => t.replace(/[A-Z]/g, (ch) => ch.toLowerCase()));
  for (const token of tokens) {
    if (FORBIDDEN_SANDBOX_TOKENS.has(token)) {
      throw new Error(`unsafe iframe sandbox token refused: ${token}`);
    }
  }
  return tokens;
}

export function validateSandboxAttribute(sandbox = DEFAULT_SANDBOX) {
  return normalizeSandboxTokens(sandbox).join(" ");
}

export function createWebViewSession({
  appId,
  sessionId,
  generation = 1,
  allowedOrigins = [],
  sandbox = DEFAULT_SANDBOX,
  createIframe = null,
  hostOrigin = globalThis.location?.origin ?? null,
} = {}) {
  if (!appId || typeof appId !== "string") {
    throw new Error("appId is required");
  }
  const normalizedTokens = normalizeSandboxTokens(sandbox);
  const safeSandbox = normalizedTokens.join(" ");
  const sandboxTokens = new Set(normalizedTokens);
  const escapable = sandboxTokens.has("allow-scripts") && sandboxTokens.has("allow-same-origin");
  const normalizedHostOrigin = typeof hostOrigin === "string" ? hostOrigin.toLowerCase() : null;
  const checkUrl = (raw) => {
    const url = validateNavigationUrl(raw, { allowedOrigins });
    if (escapable && normalizedHostOrigin && new URL(url).origin.toLowerCase() === normalizedHostOrigin) {
      throw new Error(
        "navigation blocked: allow-scripts with allow-same-origin on the host origin lets the frame escape its sandbox",
      );
    }
    return url;
  };
  let destroyed = false;
  let nextViewId = 0;
  const views = new Map();

  const ensureAlive = () => {
    if (destroyed) {
      throw new Error(`${PACKAGE_ID} session ${sessionId} is destroyed`);
    }
  };

  const mount = ({ src, partition = null } = {}) => {
    ensureAlive();
    if (partition !== null) {
      throw new DeclaredRefusalError("attachPartition");
    }
    const url = checkUrl(src);
    nextViewId += 1;
    const viewId = nextViewId;
    const iframe =
      typeof createIframe === "function"
        ? createIframe()
        : {
            tagName: "IFRAME",
            attributes: {},
            setAttribute(k, v) {
              this.attributes[k] = v;
            },
            src: "",
            removed: false,
            listeners: new Map(),
            addEventListener(name, fn) {
              this.listeners.set(name, fn);
            },
            removeEventListener(name, fn) {
              if (this.listeners.get(name) === fn) this.listeners.delete(name);
            },
            remove() {
              this.removed = true;
            },
          };
    iframe.setAttribute("sandbox", safeSandbox);
    iframe.setAttribute("referrerpolicy", "no-referrer");
    iframe.src = url;
    views.set(viewId, { iframe, url });
    return { viewId, iframe, sandbox: safeSandbox };
  };

  const navigate = (viewId, url) => {
    ensureAlive();
    const entry = views.get(viewId);
    if (!entry) {
      throw new Error(`unknown WebView handle ${viewId}`);
    }
    const nextUrl = checkUrl(url);
    entry.iframe.src = nextUrl;
    entry.url = nextUrl;
    return nextUrl;
  };

  const refusePartitionAdmin = (op) => {
    ensureAlive();
    throw new DeclaredRefusalError(op);
  };

  const blank = (iframe) => {
    iframe.src = "about:blank";
    if (typeof iframe.remove === "function") {
      iframe.remove();
    }
  };

  const unmount = (viewId) => {
    const entry = views.get(viewId);
    if (!entry) return false;
    views.delete(viewId);
    blank(entry.iframe);
    return true;
  };

  const destroy = () => {
    destroyed = true;
    for (const entry of views.values()) {
      blank(entry.iframe);
    }
    views.clear();
  };

  return {
    packageId: PACKAGE_ID,
    target: TARGET,
    appId,
    sessionId,
    generation,
    mount,
    navigate,
    unmount,
    listPartitions: () => refusePartitionAdmin("listPartitions"),
    clearPartition: () => refusePartitionAdmin("clearPartition"),
    deletePartition: () => refusePartitionAdmin("deletePartition"),
    liveCount: () => views.size,
    isDestroyed: () => destroyed,
    destroy,
  };
}

/**
 * Web host view class matching `host/web-js/views.js` `roster` contract for `<WebView>`.
 * Emits `load` when the frame finishes loading, not when navigation is requested.
 */
export class ExactWebViewElement {
  constructor({ implementation: impl, element, props = {}, events = null } = {}) {
    this.impl = impl;
    this.element = element ?? null;
    this.events = events;
    this.handle = null;
    this.currentSrc = null;
    this.onLoad = () => {
      if (this.handle && typeof this.events?.emit === "function") {
        this.events.emit("load", this.currentSrc);
      }
    };
    this.setProps(props);
  }

  setProps(props = {}) {
    if (props.partition != null && props.partition !== "") {
      throw new DeclaredRefusalError("attachPartition");
    }
    if (!props.src || props.src === this.currentSrc) return;
    if (!this.handle) {
      const mounted = this.impl.mount({ src: props.src, partition: null });
      this.handle = mounted;
      this.currentSrc = props.src;
      mounted.iframe?.addEventListener?.("load", this.onLoad);
      if (this.element && typeof this.element.appendChild === "function" && mounted.iframe) {
        this.element.appendChild(mounted.iframe);
      }
    } else {
      this.impl.navigate(this.handle.viewId, props.src);
      this.currentSrc = props.src;
    }
  }

  destroy() {
    const handle = this.handle;
    this.handle = null;
    if (!handle) return;
    handle.iframe?.removeEventListener?.("load", this.onLoad);
    this.impl.unmount(handle.viewId);
  }
}

export const roster = {
  WebView: { view: ExactWebViewElement },
};

/**
 * Web host extension entry point loaded by `host/web-js/build.mjs` (`ext-<name>.js`).
 * Session-scoped with zero global mutable state (P12) and explicit Web partition-admin refusal.
 */
export function implementation(context = {}) {
  const cfg = context.config ?? {};
  const createIframe =
    typeof cfg.createIframe === "function"
      ? cfg.createIframe
      : typeof globalThis.document?.createElement === "function"
        ? () => globalThis.document.createElement("iframe")
        : null;
  const session = createWebViewSession({
    appId: typeof cfg.appId === "string" && cfg.appId.length > 0 ? cfg.appId : "exact.web",
    sessionId: Number.isInteger(cfg.sessionId) ? cfg.sessionId : 0,
    generation: Number.isInteger(cfg.generation) ? cfg.generation : 1,
    allowedOrigins: Array.isArray(cfg.allowedOrigins) ? cfg.allowedOrigins : [],
    sandbox: typeof cfg.sandbox === "string" ? cfg.sandbox : DEFAULT_SANDBOX,
    createIframe,
  });
  return {
    mount: (args) => session.mount(args),
    navigate: (viewId, url) => session.navigate(viewId, url),
    unmount: (viewId) => session.unmount(viewId),
    listPartitions: () => session.listPartitions(),
    clearPartition: () => session.clearPartition(),
    deletePartition: () => session.deletePartition(),
    destroy: () => session.destroy(),
  };
}
