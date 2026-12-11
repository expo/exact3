// `@exact/photos` Web ES module (`picker` Beta slice, LLP 1209.003 D1 row 10).
// Permissionless `<input type="file">` picker with MIME/size/count validation,
// tracked object URL lifecycle, two-session isolation, and deterministic `destroy()` (P12).

export const PACKAGE_ID = "@exact/photos";
export const SLICE_NAME = "picker";
export const MAX_SCHEMA_SELECTION = 64;
export const DEFAULT_MAX_BYTES = 50 * 1024 * 1024;

export const ALLOWED_IMAGE_MIMES = new Set([
  "image/jpeg",
  "image/png",
  "image/webp",
  "image/heic",
  "image/heif",
  "image/gif",
]);

export const ALLOWED_VIDEO_MIMES = new Set([
  "video/mp4",
  "video/quicktime",
  "video/webm",
]);

export function validatePickedFile(
  file,
  { maxBytesPerItem = DEFAULT_MAX_BYTES, allowImages = true, allowVideos = true } = {},
) {
  if (!file || typeof file.type !== "string" || typeof file.size !== "number") {
    throw new Error("invalid file: expected File-like object with type and size");
  }
  const mime = file.type.trim().toLowerCase();
  let kind = null;
  if (allowImages && ALLOWED_IMAGE_MIMES.has(mime)) {
    kind = "image";
  } else if (allowVideos && ALLOWED_VIDEO_MIMES.has(mime)) {
    kind = "video";
  } else {
    throw new Error(`unsupported MIME type refused: ${mime || "<empty>"}`);
  }
  if (!Number.isFinite(maxBytesPerItem) || maxBytesPerItem <= 0) {
    throw new Error(`invalid maxBytesPerItem: ${maxBytesPerItem}`);
  }
  if (!Number.isFinite(file.size) || !Number.isInteger(file.size) || file.size <= 0 || file.size > maxBytesPerItem) {
    throw new Error(`file size ${file.size} outside allowed 1..=${maxBytesPerItem} bytes`);
  }
  return { kind, mimeType: mime };
}

export function buildAcceptAttribute({ allowImages = true, allowVideos = true } = {}) {
  const mimes = [];
  if (allowImages) mimes.push(...ALLOWED_IMAGE_MIMES);
  if (allowVideos) mimes.push(...ALLOWED_VIDEO_MIMES);
  return mimes.join(",");
}

export function createPhotosSession({
  sessionId,
  generation = 1,
  maxCount = 16,
  maxBytesPerItem = DEFAULT_MAX_BYTES,
  allowImages = true,
  allowVideos = true,
  createInput = null,
  createObjectURL = (file) => `blob:exact-${sessionId}-${generation}/${file.name ?? "item"}`,
  revokeObjectURL = () => {},
} = {}) {
  if (!Number.isFinite(maxCount) || !Number.isInteger(maxCount) || maxCount < 1) {
    throw new Error(`invalid maxCount: expected integer >= 1, got ${maxCount}`);
  }
  if (!Number.isFinite(maxBytesPerItem) || !Number.isInteger(maxBytesPerItem) || maxBytesPerItem < 1) {
    throw new Error(`invalid maxBytesPerItem: expected integer >= 1, got ${maxBytesPerItem}`);
  }
  const boundedMax = Math.min(maxCount, MAX_SCHEMA_SELECTION);
  let destroyed = false;
  let activeInput = null;
  const objectUrls = new Set();
  const staged = [];

  const ensureAlive = () => {
    if (destroyed) {
      throw new Error(`${PACKAGE_ID} session ${sessionId} is destroyed`);
    }
  };

  const accept = buildAcceptAttribute({ allowImages, allowVideos });

  let pending = null;

  // Resolves with the files the user chose, or none on `cancel`; listeners leave on settle.
  const awaitSelection = (input) =>
    new Promise((resolve, reject) => {
      const settle = () => {
        input.removeEventListener("change", onChange);
        input.removeEventListener("cancel", onCancel);
        pending = null;
      };
      const onChange = () => {
        settle();
        resolve(Array.from(input.files ?? []));
      };
      const onCancel = () => {
        settle();
        resolve([]);
      };
      pending = { settle, reject };
      input.addEventListener("change", onChange);
      input.addEventListener("cancel", onCancel);
      try {
        input.click();
      } catch (err) {
        settle();
        reject(err);
      }
    });

  const pickMedia = async ({ userActivation = true, foreground = true } = {}) => {
    ensureAlive();
    if (!userActivation || !foreground) {
      throw new Error("pickMedia requires foreground user activation");
    }
    if (typeof createInput !== "function") {
      throw new Error(`${PACKAGE_ID} needs a document to create <input type="file">`);
    }
    if (pending) {
      throw new Error("picker-sheet busy");
    }
    const input = createInput();
    input.type = "file";
    input.accept = accept;
    input.multiple = boundedMax > 1;
    activeInput = input;

    const files = await awaitSelection(input);
    ensureAlive();
    if (files.length === 0) {
      throw new Error("Cancelled");
    }
    if (files.length > boundedMax) {
      throw new Error(`selection count ${files.length} exceeds limit ${boundedMax}`);
    }
    // Validate the whole selection before any object URL exists (P13).
    const checked = files.map((file) => ({
      file,
      ...validatePickedFile(file, { maxBytesPerItem, allowImages, allowVideos }),
    }));
    // Session state changes only once every URL of the batch exists; a failure revokes the
    // batch's URLs so none outlives a rejected pick (P13).
    const urls = [];
    const items = [];
    try {
      for (const { file, kind, mimeType } of checked) {
        const url = createObjectURL(file);
        urls.push(url);
        items.push({
          id: `web-${sessionId}-${generation}-${staged.length + items.length + 1}`,
          kind,
          mimeType,
          byteLength: file.size,
          objectUrl: url,
        });
      }
    } catch (err) {
      for (const url of urls) {
        revokeObjectURL(url);
      }
      throw err;
    }
    for (const url of urls) {
      objectUrls.add(url);
    }
    staged.push(...items);
    return items;
  };

  const destroy = () => {
    destroyed = true;
    if (pending) {
      const { settle, reject } = pending;
      settle();
      reject(new Error(`${PACKAGE_ID} session ${sessionId} is destroyed`));
    }
    for (const url of objectUrls) {
      revokeObjectURL(url);
    }
    objectUrls.clear();
    staged.length = 0;
    if (activeInput && typeof activeInput.remove === "function") {
      activeInput.remove();
    }
    activeInput = null;
  };

  return {
    packageId: PACKAGE_ID,
    sliceName: SLICE_NAME,
    sessionId,
    generation,
    accept,
    pickMedia,
    stagedCount: () => staged.length,
    isDestroyed: () => destroyed,
    destroy,
  };
}

/**
 * Web host extension entry point loaded by `host/web-js/build.mjs` (`ext-<name>.js`).
 * Session-scoped permissionless file picker with zero global mutable state (P12) and
 * zero test-only methods (P9).
 */
export function implementation(context = {}) {
  const cfg = context.config ?? {};
  const createInput =
    typeof cfg.createInput === "function"
      ? cfg.createInput
      : typeof globalThis.document?.createElement === "function"
        ? () => globalThis.document.createElement("input")
        : null;
  const createObjectURL =
    typeof cfg.createObjectURL === "function"
      ? cfg.createObjectURL
      : typeof globalThis.URL?.createObjectURL === "function"
        ? (file) => globalThis.URL.createObjectURL(file)
        : undefined;
  const revokeObjectURL =
    typeof cfg.revokeObjectURL === "function"
      ? cfg.revokeObjectURL
      : typeof globalThis.URL?.revokeObjectURL === "function"
        ? (url) => globalThis.URL.revokeObjectURL(url)
        : undefined;

  const session = createPhotosSession({
    sessionId: Number.isInteger(cfg.sessionId) ? cfg.sessionId : 0,
    generation: Number.isInteger(cfg.generation) ? cfg.generation : 1,
    maxCount: Number.isInteger(cfg.maxCount) ? cfg.maxCount : 16,
    maxBytesPerItem: Number.isInteger(cfg.maxBytesPerItem) ? cfg.maxBytesPerItem : DEFAULT_MAX_BYTES,
    allowImages: cfg.allowImages ?? true,
    allowVideos: cfg.allowVideos ?? true,
    createInput,
    ...(createObjectURL ? { createObjectURL } : {}),
    ...(revokeObjectURL ? { revokeObjectURL } : {}),
  });
  return {
    pickMedia: (args) => session.pickMedia(args),
    destroy: () => session.destroy(),
  };
}
