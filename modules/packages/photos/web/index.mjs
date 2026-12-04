// @exact/photos real Web host adapter (LLP 1210.005 D2/D4, P12, P14).
// Uses browser <input type="file" accept="image/*,video/*"> picker with <= 4 MiB upload handoff cap
// and zero global mutable state.

export const PACKAGE_ID = "@exact/photos";
export const LINK_SYMBOLS = Object.freeze([
  "exact_pkg_photos_picker",
  "exact_pkg_photos_library",
]);
export const MAX_UPLOAD_BYTES = 4 * 1024 * 1024;
export const MAX_PICK_ASSETS = 64;
export const MAX_LIBRARY_ASSETS = 500;

export class ExactModuleError extends Error {
  constructor(code, message) {
    super(message || code);
    this.name = "ExactModuleError";
    this.code = code;
  }
}

function classifyMediaKind(file) {
  const mime = String(file?.type || "").toLowerCase();
  if (mime.startsWith("video/")) {
    return "video";
  }
  const name = String(file?.name || "").toLowerCase();
  if (/\.(mp4|mov|webm|m4v|mkv)$/.test(name)) {
    return "video";
  }
  return "image";
}

export function createPhotosAdapter(options = {}) {
  const hostDocument = options.document ?? (typeof document !== "undefined" ? document : null);
  const hostWindow = options.window ?? (typeof window !== "undefined" ? window : null);
  let destroyed = false;
  let activeCancel = null;
  let nextAssetSeq = 1;

  function assertLive() {
    if (destroyed) {
      throw new ExactModuleError("Destroyed", "photos adapter has been destroyed");
    }
  }

  async function pickMedia(argsOrOptions = {}, callOptions = {}) {
    assertLive();
    const signal = callOptions?.signal ?? argsOrOptions?.signal;
    const maxBytes = callOptions?.maxBytes ?? argsOrOptions?.maxBytes ?? MAX_UPLOAD_BYTES;
    const capture = callOptions?.capture ?? argsOrOptions?.capture ?? false;
    const boundedMaxBytes = Math.min(Math.max(1, maxBytes), MAX_UPLOAD_BYTES);

    if (signal?.aborted) {
      throw new ExactModuleError("Cancelled", "photo picker aborted before launch");
    }
    if (activeCancel !== null) {
      throw new ExactModuleError("Busy", "photo picker sheet is already active");
    }
    if (!hostDocument || typeof hostDocument.createElement !== "function") {
      throw new ExactModuleError("DeclaredRefusal", "DOM document is unavailable for file picker");
    }

    const input = hostDocument.createElement("input");
    input.type = "file";
    input.accept = "image/*,video/*";
    input.multiple = !capture;
    if (capture) {
      input.setAttribute("capture", "environment");
    }
    input.style.display = "none";
    hostDocument.body?.appendChild(input);

    return new Promise((resolve, reject) => {
      let settled = false;

      const finish = (err, value) => {
        if (settled) return;
        settled = true;
        cleanup();
        if (err) {
          reject(err);
        } else {
          resolve(value);
        }
      };

      const onChange = () => {
        const files = Array.from(input.files || []).slice(0, MAX_PICK_ASSETS);
        if (files.length === 0) {
          finish(new ExactModuleError("Cancelled", "no media selected"));
          return;
        }
        const assets = [];
        for (const file of files) {
          if (typeof file.size === "number" && file.size > boundedMaxBytes) {
            finish(
              new ExactModuleError(
                "PayloadTooLarge",
                `selected asset ${file.name || "file"} exceeds ${boundedMaxBytes} byte upload cap`,
              ),
            );
            return;
          }
          assets.push({
            id: `web-asset-${nextAssetSeq++}`,
            kind: classifyMediaKind(file),
            name: file.name || "",
            mimeType: file.type || "application/octet-stream",
            size: file.size || 0,
            file,
          });
        }
        finish(null, assets);
      };

      const onCancel = () => {
        finish(new ExactModuleError("Cancelled", "photo picker dismissed"));
      };

      const onAbort = () => {
        finish(new ExactModuleError("Cancelled", "photo picker cancelled by AbortSignal"));
      };

      const cleanup = () => {
        activeCancel = null;
        input.removeEventListener("change", onChange);
        input.removeEventListener("cancel", onCancel);
        if (signal && typeof signal.removeEventListener === "function") {
          signal.removeEventListener("abort", onAbort);
        }
        input.remove?.();
      };

      activeCancel = () => {
        finish(new ExactModuleError("Cancelled", "photos adapter destroyed"));
      };

      input.addEventListener("change", onChange, { once: true });
      input.addEventListener("cancel", onCancel, { once: true });
      if (signal && typeof signal.addEventListener === "function") {
        signal.addEventListener("abort", onAbort, { once: true });
      }
      input.click();
    });
  }

  async function queryLibrary(argsOrOptions = {}, callOptions = {}) {
    assertLive();
    const signal = callOptions?.signal ?? argsOrOptions?.signal;
    if (signal?.aborted) {
      throw new ExactModuleError("Cancelled", "library query aborted");
    }
    if (!hostWindow || typeof hostWindow.showDirectoryPicker !== "function") {
      throw new ExactModuleError(
        "GrantDenied",
        "browser directory library access requires File System Access permission",
      );
    }
    try {
      const dir = await hostWindow.showDirectoryPicker({ mode: "read" });
      const assets = [];
      for await (const [, handle] of dir.entries()) {
        if (signal?.aborted || destroyed) {
          throw new ExactModuleError("Cancelled", "library query cancelled");
        }
        if (handle.kind !== "file") continue;
        const file = await handle.getFile();
        const mime = String(file.type || "");
        if (!mime.startsWith("image/") && !mime.startsWith("video/")) continue;
        assets.push({
          id: `web-lib-${nextAssetSeq++}`,
          kind: classifyMediaKind(file),
        });
        if (assets.length >= MAX_LIBRARY_ASSETS) break;
      }
      return assets;
    } catch (err) {
      if (err instanceof ExactModuleError) throw err;
      throw new ExactModuleError("GrantDenied", err?.message || "library access denied");
    }
  }

  function destroy() {
    destroyed = true;
    if (activeCancel) {
      const stop = activeCancel;
      activeCancel = null;
      stop();
    }
  }

  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    pickMedia,
    queryLibrary,
    destroy,
  });
}

export async function pickMedia(options = {}) {
  const adapter = createPhotosAdapter(options);
  try {
    return await adapter.pickMedia(options);
  } finally {
    adapter.destroy();
  }
}

export async function queryLibrary(options = {}) {
  const adapter = createPhotosAdapter(options);
  try {
    return await adapter.queryLibrary(options);
  } finally {
    adapter.destroy();
  }
}
