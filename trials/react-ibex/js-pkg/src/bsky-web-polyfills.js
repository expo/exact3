// Lightweight Web / Intl / URL / Crypto / AbortController / Node-compat polyfills
// for running unmodified Bluesky (`bluesky-social/social-app`) inside ibex3.

globalThis.JS_SHA256_NO_NODE_JS = true;
if (typeof globalThis.process === "undefined") {
  globalThis.process = {
    env: { NODE_ENV: "production", EXPO_OS: "ios", EXPO_PUBLIC_ENV: "production" },
    platform: "ios",
    browser: true,
    nextTick(cb, ...args) {
      Promise.resolve().then(() => cb(...args));
    },
    cwd: () => "/",
  };
}

if (typeof globalThis.location === "undefined") {
  globalThis.location = {
    href: "https://bsky.app/",
    origin: "https://bsky.app",
    protocol: "https:",
    host: "bsky.app",
    hostname: "bsky.app",
    port: "",
    pathname: "/",
    search: "",
    hash: "",
    assign: () => {},
    replace: () => {},
    reload: () => {},
  };
}

if (typeof globalThis.localStorage === "undefined") {
  const mkStorage = () => {
    const m = new Map();
    return {
      getItem: (k) => (m.has(String(k)) ? m.get(String(k)) : null),
      setItem: (k, v) => { m.set(String(k), String(v)); },
      removeItem: (k) => { m.delete(String(k)); },
      clear: () => { m.clear(); },
      get length() { return m.size; },
      key: (i) => Array.from(m.keys())[i] ?? null,
    };
  };
  globalThis.localStorage = mkStorage();
  globalThis.sessionStorage = mkStorage();
}

if (typeof globalThis.DOMException === "undefined") {
  globalThis.DOMException = class DOMException extends Error {
    constructor(message = "", name = "Error") {
      super(message);
      this.name = name;
    }
  };
}

if (typeof globalThis.Event === "undefined") {
  globalThis.Event = class Event {
    constructor(type, init = {}) {
      this.type = String(type);
      this.bubbles = Boolean(init.bubbles);
      this.cancelable = Boolean(init.cancelable);
      this.defaultPrevented = false;
    }
    preventDefault() { this.defaultPrevented = true; }
    stopPropagation() {}
  };
}

if (typeof globalThis.CustomEvent === "undefined") {
  globalThis.CustomEvent = class CustomEvent extends globalThis.Event {
    constructor(type, init = {}) {
      super(type, init);
      this.detail = init.detail;
    }
  };
}

if (typeof globalThis.EventTarget === "undefined") {
  globalThis.EventTarget = class EventTarget {
    constructor() { this._ev = new Map(); }
    addEventListener(type, fn) {
      if (typeof fn !== "function") return;
      if (!this._ev.has(type)) this._ev.set(type, new Set());
      this._ev.get(type).add(fn);
    }
    removeEventListener(type, fn) {
      const s = this._ev.get(type);
      if (s) s.delete(fn);
    }
    dispatchEvent(ev) {
      const s = this._ev.get(ev && ev.type);
      if (s) for (const fn of s) { try { fn(ev); } catch (_e) {} }
      return true;
    }
  };
}

if (typeof globalThis.matchMedia !== "function") {
  globalThis.matchMedia = (query) => ({
    matches: false,
    media: String(query || ""),
    addListener: () => {},
    removeListener: () => {},
    addEventListener: () => {},
    removeEventListener: () => {},
    dispatchEvent: () => false,
  });
}

if (typeof globalThis.TextEncoder === "undefined") {
  globalThis.TextEncoder = class TextEncoder {
    encode(str = "") {
      const s = String(str);
      const out = [];
      for (let i = 0; i < s.length; i++) {
        let c = s.charCodeAt(i);
        if (c < 0x80) out.push(c);
        else if (c < 0x800) out.push(0xc0 | (c >> 6), 0x80 | (c & 0x3f));
        else out.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 0x3f), 0x80 | (c & 0x3f));
      }
      return new Uint8Array(out);
    }
  };
}

if (typeof globalThis.TextDecoder === "undefined") {
  globalThis.TextDecoder = class TextDecoder {
    decode(buf) {
      if (!buf) return "";
      const bytes = buf instanceof Uint8Array ? buf : new Uint8Array(buf);
      let s = "";
      for (let i = 0; i < bytes.length; i++) s += String.fromCharCode(bytes[i]);
      return s;
    }
  };
}

if (typeof globalThis.Buffer === "undefined") {
  globalThis.Buffer = {
    isBuffer: (x) => x instanceof Uint8Array,
    from(input, enc) {
      if (input instanceof Uint8Array) return new Uint8Array(input);
      if (typeof input === "string") {
        if (enc === "base64") {
          const bin = globalThis.atob(input);
          const arr = new Uint8Array(bin.length);
          for (let i = 0; i < bin.length; i++) arr[i] = bin.charCodeAt(i);
          return arr;
        }
        return new globalThis.TextEncoder().encode(input);
      }
      return new Uint8Array(input || 0);
    },
    alloc: (n) => new Uint8Array(n),
    concat(list) {
      const total = list.reduce((a, b) => a + b.length, 0);
      const out = new Uint8Array(total);
      let off = 0;
      for (const b of list) { out.set(b, off); off += b.length; }
      return out;
    },
  };
}

if (typeof globalThis.requestIdleCallback !== "function") {
  globalThis.requestIdleCallback = (cb) => setTimeout(() => cb({ didTimeout: false, timeRemaining: () => 16 }), 1);
  globalThis.cancelIdleCallback = (id) => clearTimeout(id);
}

if (typeof globalThis.navigator === "undefined") {
  globalThis.navigator = {
    userAgent: "Exact3/1.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X)",
    language: "en-US",
    languages: ["en-US", "en"],
    product: "ReactNative",
    onLine: true,
  };
}

if (typeof globalThis.addEventListener !== "function") {
  globalThis.addEventListener = () => {};
  globalThis.removeEventListener = () => {};
}

if (typeof globalThis.crypto === "undefined") {
  let seed = 0x12345678;
  const nextByte = () => {
    seed = (seed * 1664525 + 1013904223) >>> 0;
    return (seed >>> 16) & 0xff;
  };
  globalThis.crypto = {
    getRandomValues(arr) {
      for (let i = 0; i < arr.length; i++) arr[i] = nextByte();
      return arr;
    },
    randomUUID() {
      const hex = [];
      for (let i = 0; i < 16; i++) hex.push(nextByte().toString(16).padStart(2, "0"));
      hex[6] = ((parseInt(hex[6], 16) & 0x0f) | 0x40).toString(16).padStart(2, "0");
      hex[8] = ((parseInt(hex[8], 16) & 0x3f) | 0x80).toString(16).padStart(2, "0");
      return `${hex.slice(0, 4).join("")}-${hex.slice(4, 6).join("")}-${hex.slice(6, 8).join("")}-${hex.slice(8, 10).join("")}-${hex.slice(10).join("")}`;
    },
    subtle: {
      async digest() {
        return new Uint8Array(32).buffer;
      },
    },
  };
}

if (typeof globalThis.atob !== "function") {
  const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  globalThis.btoa = (str) => {
    const s = String(str);
    let out = "";
    for (let i = 0; i < s.length; i += 3) {
      const a = s.charCodeAt(i);
      const b = i + 1 < s.length ? s.charCodeAt(i + 1) : 0;
      const c = i + 2 < s.length ? s.charCodeAt(i + 2) : 0;
      const n = (a << 16) | (b << 8) | c;
      out += B64[(n >> 18) & 63] + B64[(n >> 12) & 63];
      out += i + 1 < s.length ? B64[(n >> 6) & 63] : "=";
      out += i + 2 < s.length ? B64[n & 63] : "=";
    }
    return out;
  };
  globalThis.atob = (str) => {
    const s = String(str).replace(/=+$/, "");
    let out = "";
    for (let i = 0; i < s.length; i += 4) {
      const n =
        (B64.indexOf(s[i]) << 18) |
        (B64.indexOf(s[i + 1]) << 12) |
        ((B64.indexOf(s[i + 2]) & 63) << 6) |
        (B64.indexOf(s[i + 3]) & 63);
      out += String.fromCharCode((n >> 16) & 255);
      if (i + 2 < s.length) out += String.fromCharCode((n >> 8) & 255);
      if (i + 3 < s.length) out += String.fromCharCode(n & 255);
    }
    return out;
  };
}

if (typeof globalThis.structuredClone !== "function") {
  globalThis.structuredClone = (val) => {
    if (val === null || typeof val !== "object") return val;
    try {
      return JSON.parse(JSON.stringify(val));
    } catch (_e) {
      return val;
    }
  };
}

if (typeof globalThis.AbortController === "undefined") {
  class SimpleAbortSignal {
    constructor() {
      this.aborted = false;
      this.reason = undefined;
      this._listeners = new Set();
    }
    addEventListener(_type, fn) {
      if (typeof fn === "function") this._listeners.add(fn);
    }
    removeEventListener(_type, fn) {
      this._listeners.delete(fn);
    }
    throwIfAborted() {
      if (this.aborted) throw this.reason || new Error("Aborted");
    }
  }
  globalThis.AbortSignal = SimpleAbortSignal;
  globalThis.AbortController = class AbortController {
    constructor() {
      this.signal = new SimpleAbortSignal();
    }
    abort(reason) {
      if (this.signal.aborted) return;
      this.signal.aborted = true;
      this.signal.reason = reason || new Error("Aborted");
      for (const fn of this.signal._listeners) {
        try {
          fn({ type: "abort" });
        } catch (_e) {}
      }
    }
  };
}

if (typeof globalThis.Headers === "undefined") {
  globalThis.Headers = class Headers {
    constructor(init) {
      this._map = new Map();
      if (init && typeof init === "object") {
        if (init instanceof Headers) {
          for (const [k, v] of init._map.entries()) this._map.set(k, v);
        } else if (Array.isArray(init)) {
          for (const [k, v] of init) this.set(k, v);
        } else {
          for (const k of Object.keys(init)) this.set(k, init[k]);
        }
      }
    }
    get(k) {
      return this._map.get(String(k).toLowerCase()) ?? null;
    }
    set(k, v) {
      this._map.set(String(k).toLowerCase(), String(v));
    }
    append(k, v) {
      const key = String(k).toLowerCase();
      const prev = this._map.get(key);
      this._map.set(key, prev ? `${prev}, ${v}` : String(v));
    }
    has(k) {
      return this._map.has(String(k).toLowerCase());
    }
    delete(k) {
      this._map.delete(String(k).toLowerCase());
    }
    forEach(cb) {
      for (const [k, v] of this._map.entries()) cb(v, k, this);
    }
    entries() {
      return this._map.entries();
    }
    [Symbol.iterator]() {
      return this._map.entries();
    }
  };
}

if (typeof globalThis.URLSearchParams === "undefined") {
  globalThis.URLSearchParams = class URLSearchParams {
    constructor(init) {
      this._pairs = [];
      if (typeof init === "string") {
        const s = init.startsWith("?") ? init.slice(1) : init;
        if (s) {
          for (const part of s.split("&")) {
            const idx = part.indexOf("=");
            const k = decodeURIComponent((idx >= 0 ? part.slice(0, idx) : part).replace(/\+/g, " "));
            const v = idx >= 0 ? decodeURIComponent(part.slice(idx + 1).replace(/\+/g, " ")) : "";
            this._pairs.push([k, v]);
          }
        }
      } else if (Array.isArray(init)) {
        for (const [k, v] of init) this._pairs.push([String(k), String(v)]);
      } else if (init && typeof init === "object") {
        for (const k of Object.keys(init)) this._pairs.push([k, String(init[k])]);
      }
    }
    get(k) {
      const p = this._pairs.find(([key]) => key === k);
      return p ? p[1] : null;
    }
    getAll(k) {
      return this._pairs.filter(([key]) => key === k).map(([, v]) => v);
    }
    set(k, v) {
      this.delete(k);
      this._pairs.push([String(k), String(v)]);
    }
    append(k, v) {
      this._pairs.push([String(k), String(v)]);
    }
    delete(k) {
      this._pairs = this._pairs.filter(([key]) => key !== k);
    }
    has(k) {
      return this._pairs.some(([key]) => key === k);
    }
    toString() {
      return this._pairs
        .map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`)
        .join("&");
    }
    forEach(cb) {
      for (const [k, v] of this._pairs) cb(v, k, this);
    }
    entries() {
      return this._pairs[Symbol.iterator]();
    }
    [Symbol.iterator]() {
      return this._pairs[Symbol.iterator]();
    }
  };
}

if (typeof globalThis.URL === "undefined") {
  globalThis.URL = class URL {
    constructor(input, base) {
      let raw = String(input);
      if (base && !/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(raw)) {
        const b = new URL(String(base));
        if (raw.startsWith("/")) {
          raw = `${b.origin}${raw}`;
        } else {
          raw = `${b.origin}/${raw}`;
        }
      }
      const m = /^([a-zA-Z][a-zA-Z0-9+.-]*:)\/\/([^/?#]*)([^?#]*)(\?[^#]*)?(#.*)?$/.exec(raw);
      if (!m) {
        this.protocol = "https:";
        this.host = "";
        this.hostname = "";
        this.port = "";
        this.pathname = raw;
        this.search = "";
        this.hash = "";
        this.origin = "";
        this.searchParams = new URLSearchParams("");
        this.href = raw;
        return;
      }
      this.protocol = m[1].toLowerCase();
      this.host = m[2] || "";
      const colon = this.host.lastIndexOf(":");
      this.hostname = colon >= 0 ? this.host.slice(0, colon) : this.host;
      this.port = colon >= 0 ? this.host.slice(colon + 1) : "";
      this.pathname = m[3] || "/";
      this.search = m[4] || "";
      this.hash = m[5] || "";
      this.origin = `${this.protocol}//${this.host}`;
      this.searchParams = new URLSearchParams(this.search);
      this.href = raw;
    }
    toString() {
      const q = this.searchParams.toString();
      return `${this.protocol}//${this.host}${this.pathname}${q ? "?" + q : ""}${this.hash}`;
    }
    static canParse(input, base) {
      try {
        new URL(input, base);
        return true;
      } catch (_e) {
        return false;
      }
    }
  };
}

if (typeof globalThis.Request === "undefined") {
  globalThis.Request = class Request {
    constructor(input, init = {}) {
      this.url = typeof input === "string" ? input : input.url;
      this.method = init.method || "GET";
      this.headers = new Headers(init.headers);
      this.body = init.body || null;
    }
  };
}

if (typeof globalThis.Response === "undefined") {
  globalThis.Response = class Response {
    constructor(body = "", init = {}) {
      this._body = typeof body === "string" ? body : String(body || "");
      this.status = init.status || 200;
      this.ok = this.status >= 200 && this.status < 300;
      this.headers = new Headers(init.headers);
    }
    text() {
      return Promise.resolve(this._body);
    }
    json() {
      return Promise.resolve(JSON.parse(this._body || "{}"));
    }
    arrayBuffer() {
      const bytes = new Uint8Array(this._body.length);
      for (let i = 0; i < this._body.length; i++) bytes[i] = this._body.charCodeAt(i) & 0xff;
      return Promise.resolve(bytes.buffer);
    }
  };
}

if (typeof Object.hasOwn !== "function") {
  Object.hasOwn = (obj, prop) => Object.prototype.hasOwnProperty.call(obj, prop);
}
if (typeof Array.prototype.at !== "function") {
  Array.prototype.at = function at(n) {
    const idx = Math.trunc(n) || 0;
    return this[idx < 0 ? this.length + idx : idx];
  };
}
if (typeof String.prototype.at !== "function") {
  String.prototype.at = function at(n) {
    const idx = Math.trunc(n) || 0;
    const k = idx < 0 ? this.length + idx : idx;
    return k >= 0 && k < this.length ? this[k] : undefined;
  };
}
if (typeof Array.prototype.findLast !== "function") {
  Array.prototype.findLast = function findLast(fn, thisArg) {
    for (let i = this.length - 1; i >= 0; i--) {
      if (fn.call(thisArg, this[i], i, this)) return this[i];
    }
    return undefined;
  };
}
if (typeof Array.prototype.findLastIndex !== "function") {
  Array.prototype.findLastIndex = function findLastIndex(fn, thisArg) {
    for (let i = this.length - 1; i >= 0; i--) {
      if (fn.call(thisArg, this[i], i, this)) return i;
    }
    return -1;
  };
}
if (typeof Array.prototype.toSorted !== "function") {
  Array.prototype.toSorted = function toSorted(cmp) {
    return this.slice().sort(cmp);
  };
}
if (typeof Array.prototype.toReversed !== "function") {
  Array.prototype.toReversed = function toReversed() {
    return this.slice().reverse();
  };
}
if (typeof Promise.withResolvers !== "function") {
  Promise.withResolvers = function withResolvers() {
    let resolve, reject;
    const promise = new Promise((res, rej) => {
      resolve = res;
      reject = rej;
    });
    return { promise, resolve, reject };
  };
}

if (typeof globalThis.Intl === "undefined") {
  const toLocaleList = (locales) => {
    if (locales == null) return [];
    const arr = Array.isArray(locales) ? locales : [locales];
    return arr.map((l) => String(l || "en-US").replace(/_/g, "-"));
  };
  globalThis.Intl = {
    getCanonicalLocales(locales) {
      return Array.from(new Set(toLocaleList(locales)));
    },
    supportedValuesOf() {
      return [];
    },
    NumberFormat: class NumberFormat {
      static supportedLocalesOf(l) {
        return toLocaleList(l);
      }
      constructor(_locale, opts) {
        this._opts = opts || {};
      }
      format(n) {
        const num = Number(n);
        if (!Number.isFinite(num)) return String(n);
        if (this._opts.notation === "compact") {
          if (Math.abs(num) >= 1e6) return `${(num / 1e6).toFixed(1)}M`;
          if (Math.abs(num) >= 1e3) return `${(num / 1e3).toFixed(1)}K`;
        }
        return String(num);
      }
      formatToParts(n) {
        return [{ type: "integer", value: this.format(n) }];
      }
      resolvedOptions() {
        return { locale: "en-US" };
      }
    },
    DateTimeFormat: class DateTimeFormat {
      static supportedLocalesOf(l) {
        return toLocaleList(l);
      }
      constructor(_locale, opts) {
        this._opts = opts || {};
      }
      format(d) {
        const dt = d instanceof Date ? d : new Date(d);
        return dt.toISOString ? dt.toISOString().slice(0, 10) : String(d);
      }
      formatToParts(d) {
        return [{ type: "literal", value: this.format(d) }];
      }
      resolvedOptions() {
        return { locale: "en-US", timeZone: "UTC" };
      }
    },
    PluralRules: class PluralRules {
      static supportedLocalesOf(l) {
        return toLocaleList(l);
      }
      select(n) {
        return Number(n) === 1 ? "one" : "other";
      }
      resolvedOptions() {
        return { locale: "en-US", pluralCategories: ["one", "other"] };
      }
    },
    RelativeTimeFormat: class RelativeTimeFormat {
      static supportedLocalesOf(l) {
        return toLocaleList(l);
      }
      format(value, unit) {
        const n = Number(value);
        return n < 0 ? `${Math.abs(n)} ${unit} ago` : `in ${n} ${unit}`;
      }
      resolvedOptions() {
        return { locale: "en-US" };
      }
    },
    ListFormat: class ListFormat {
      static supportedLocalesOf(l) {
        return toLocaleList(l);
      }
      format(list) {
        return Array.from(list || []).join(", ");
      }
      resolvedOptions() {
        return { locale: "en-US" };
      }
    },
    DisplayNames: class DisplayNames {
      static supportedLocalesOf(l) {
        return toLocaleList(l);
      }
      of(code) {
        return String(code);
      }
    },
    Locale: class Locale {
      constructor(tag) {
        const parts = String(tag || "en-US").split("-");
        this.baseName = String(tag || "en-US");
        this.language = parts[0] || "en";
        this.region = parts[1] || "US";
      }
      maximize() {
        return this;
      }
      minimize() {
        return this;
      }
      toString() {
        return this.baseName;
      }
    },
    Collator: class Collator {
      static supportedLocalesOf(l) {
        return toLocaleList(l);
      }
      compare(a, b) {
        return String(a).localeCompare(String(b));
      }
    },
    Segmenter: class Segmenter {
      static supportedLocalesOf(l) {
        return toLocaleList(l);
      }
      segment(s) {
        const arr = Array.from(String(s || ""));
        return arr.map((segment, index) => ({ segment, index, input: String(s) }));
      }
    },
  };
}
