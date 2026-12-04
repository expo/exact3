// @exact/clipboard real Web host adapter (LLP 1210.005 D2/D4, P12, P14).
// Uses W3C Async Clipboard API (navigator.clipboard) with HTML sanitization and zero global state.

export const PACKAGE_ID = "@exact/clipboard";
export const LINK_SYMBOLS = Object.freeze(["exact_clipboard_core"]);
export const MAX_CLIPBOARD_BYTES = 64 * 1024 * 1024;

export class ExactModuleError extends Error {
  constructor(code, message) {
    super(message || code);
    this.name = "ExactModuleError";
    this.code = code;
  }
}

const DROP_BODY_RE = /<(script|style|iframe|object|embed|svg)\b[^>]*>[\s\S]*?<\/\1>/gi;
const DROP_VOID_RE = /<(script|style|iframe|object|embed|svg)\b[^>]*\/?>/gi;
const ALLOWED_TAGS = new Set([
  "a",
  "b",
  "blockquote",
  "br",
  "code",
  "div",
  "em",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "hr",
  "i",
  "li",
  "ol",
  "p",
  "pre",
  "span",
  "strong",
  "table",
  "tbody",
  "td",
  "th",
  "thead",
  "tr",
  "u",
  "ul",
]);

function utf8Bytes(str) {
  return new TextEncoder().encode(str).byteLength;
}

export function sanitizeHtml(input) {
  if (typeof input !== "string") {
    throw new ExactModuleError("INVALID_ARGUMENT", "html must be a string");
  }
  if (utf8Bytes(input) > MAX_CLIPBOARD_BYTES) {
    throw new ExactModuleError("PAYLOAD_TOO_LARGE", "clipboard HTML exceeds 64 MiB limit");
  }
  const stripped = input.replace(DROP_BODY_RE, "").replace(DROP_VOID_RE, "");
  return stripped.replace(/<\/?([a-zA-Z0-9]+)\b([^>]*)>/g, (match, rawTag, rawAttrs) => {
    const tag = rawTag.toLowerCase();
    if (!ALLOWED_TAGS.has(tag)) {
      return "";
    }
    if (match.startsWith("</")) {
      return `</${tag}>`;
    }
    if (tag === "a") {
      const hrefMatch = rawAttrs.match(/href\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/i);
      const href = hrefMatch ? hrefMatch[1] || hrefMatch[2] || hrefMatch[3] || "" : "";
      const cleanScheme = href.replace(/[\s\u0000-\u001f]+/g, "").toLowerCase();
      if (
        cleanScheme.startsWith("https://") ||
        cleanScheme.startsWith("http://") ||
        cleanScheme.startsWith("mailto:")
      ) {
        return `<a href="${href.replace(/"/g, "&quot;")}">`;
      }
    }
    return `<${tag}>`;
  });
}

export function createClipboardAdapter(options = {}) {
  const hostNavigator =
    options.navigator ?? (typeof navigator !== "undefined" ? navigator : null);
  const ClipboardItemCtor =
    options.ClipboardItem ?? (typeof ClipboardItem !== "undefined" ? ClipboardItem : null);
  let destroyed = false;

  function assertLive(signal) {
    if (destroyed) {
      throw new ExactModuleError("Destroyed", "clipboard adapter has been destroyed");
    }
    if (signal?.aborted) {
      throw new ExactModuleError("Cancelled", "clipboard operation aborted");
    }
    if (!hostNavigator?.clipboard) {
      throw new ExactModuleError("PERMISSION_DENIED", "navigator.clipboard is unavailable");
    }
  }

  async function readText(argsOrOptions = {}, callOptions = {}) {
    const signal = callOptions?.signal ?? argsOrOptions?.signal;
    assertLive(signal);
    try {
      const text = await hostNavigator.clipboard.readText();
      if (signal?.aborted || destroyed) {
        throw new ExactModuleError("Cancelled", "clipboard read cancelled");
      }
      return { text: text.length > 0 ? text : null };
    } catch (err) {
      if (err instanceof ExactModuleError) throw err;
      throw new ExactModuleError("PERMISSION_DENIED", err?.message || "clipboard read denied");
    }
  }

  async function writeText(args = {}, callOptions = {}) {
    const { signal } = callOptions;
    assertLive(signal);
    const text = typeof args === "string" ? args : args.text;
    if (typeof text !== "string") {
      throw new ExactModuleError("INVALID_ARGUMENT", "text must be a string");
    }
    if (utf8Bytes(text) > MAX_CLIPBOARD_BYTES) {
      throw new ExactModuleError("PAYLOAD_TOO_LARGE", "clipboard text exceeds 64 MiB limit");
    }
    await hostNavigator.clipboard.writeText(text);
  }

  async function writeHtml(args = {}, callOptions = {}) {
    const { signal } = callOptions;
    assertLive(signal);
    const rawHtml = typeof args === "string" ? args : args.html;
    const clean = sanitizeHtml(rawHtml);
    if (
      ClipboardItemCtor &&
      typeof hostNavigator.clipboard.write === "function" &&
      typeof Blob === "function"
    ) {
      const item = new ClipboardItemCtor({
        "text/html": new Blob([clean], { type: "text/html" }),
        "text/plain": new Blob([clean.replace(/<[^>]+>/g, "")], { type: "text/plain" }),
      });
      await hostNavigator.clipboard.write([item]);
    } else {
      await hostNavigator.clipboard.writeText(clean);
    }
    return clean;
  }

  function destroy() {
    destroyed = true;
  }

  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    readText,
    writeText,
    writeHtml,
    destroy,
  });
}

export async function readText(options = {}) {
  const adapter = createClipboardAdapter(options);
  try {
    return await adapter.readText(options);
  } finally {
    adapter.destroy();
  }
}

export async function writeText(args, options = {}) {
  const adapter = createClipboardAdapter(options);
  try {
    return await adapter.writeText(args, options);
  } finally {
    adapter.destroy();
  }
}

export async function writeHtml(args, options = {}) {
  const adapter = createClipboardAdapter(options);
  try {
    return await adapter.writeHtml(args, options);
  } finally {
    adapter.destroy();
  }
}
