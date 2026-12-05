// @exact/in-app-browser real Web host adapter (LLP 1210.005 D2/D4, P12, P14).
// Validates http(s) URLs and opens an isolated browser tab via window.open(..., "noopener,noreferrer").

export const PACKAGE_ID = "@exact/in-app-browser";
export const LINK_SYMBOLS = Object.freeze(["exact_pkg_in_app_browser_core"]);

export class ExactModuleError extends Error {
  constructor(code, message) {
    super(message || code);
    this.name = "ExactModuleError";
    this.code = code;
  }
}

export function validateHttpUrl(raw) {
  if (typeof raw !== "string" || raw.length === 0 || raw.length > 4096) {
    throw new ExactModuleError("UnsafeUrl", "url must be a non-empty http(s) string");
  }
  let parsed;
  try {
    parsed = new URL(raw);
  } catch (_) {
    throw new ExactModuleError("UnsafeUrl", `invalid url: ${raw}`);
  }
  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
    throw new ExactModuleError("UnsafeUrl", `disallowed url scheme: ${parsed.protocol}`);
  }
  return parsed.toString();
}

export function createInAppBrowserAdapter(options = {}) {
  const hostWindow = options.window ?? (typeof window !== "undefined" ? window : null);
  let destroyed = false;
  let presented = false;
  let openedHandle = null;

  async function open(args = {}, callOptions = {}) {
    if (destroyed) {
      throw new ExactModuleError("Destroyed", "in-app-browser adapter has been destroyed");
    }
    const { signal } = callOptions;
    if (signal?.aborted) {
      throw new ExactModuleError("Cancelled", "in-app-browser open aborted");
    }
    if (presented) {
      throw new ExactModuleError("Busy", "in-app-browser sheet is already presented");
    }
    const url = validateHttpUrl(args?.url);
    if (!hostWindow || typeof hostWindow.open !== "function") {
      throw new ExactModuleError("PresentationFailed", "window.open is unavailable");
    }
    presented = true;
    try {
      const popup = hostWindow.open(url, "_blank", "noopener,noreferrer");
      if (!popup) {
        presented = false;
        throw new ExactModuleError(
          "PresentationFailed",
          "browser blocked popup window presentation",
        );
      }
      openedHandle = popup;
      if (signal && typeof signal.addEventListener === "function") {
        signal.addEventListener(
          "abort",
          () => {
            try {
              openedHandle?.close?.();
            } catch (_) {}
            openedHandle = null;
            presented = false;
          },
          { once: true },
        );
      }
      presented = false;
    } catch (err) {
      presented = false;
      if (err instanceof ExactModuleError) {
        throw err;
      }
      throw new ExactModuleError("PresentationFailed", err?.message || "window.open failed");
    }
  }

  function destroy() {
    destroyed = true;
    presented = false;
    try {
      openedHandle?.close?.();
    } catch (_) {}
    openedHandle = null;
  }

  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    open,
    destroy,
  });
}

export async function open(args = {}, options = {}) {
  const adapter = createInAppBrowserAdapter(options);
  try {
    return await adapter.open(args, options);
  } finally {
    adapter.destroy();
  }
}
