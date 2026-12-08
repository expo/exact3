// The replay platform for one SDK fixture, evaluated before its bundle.
//
// It defines the platform units js/ibex/sdk-matrix/trace.mjs gives the recording
// host (fetch and Response, timers, WebSocket, the bell fixture's silence),
// over ibex3's own URL, Headers and TextEncoder, and sends every request to
// the turn host as the trace line node wrote. Completions wait in `queue`;
// the carrier runs one per `pump()` after each microtask drain, as the
// recording host runs one per macrotask. `UNITS` is defined before this text.
const host = (op, entry) => JSON.parse(__exact_turn_host(op, JSON.stringify({ op, ...entry })));
const queue = [];
const later = effect => { queue.push(effect); };

export function pump() {
  if (queue.length === 0) return false;
  queue.shift()();
  return true;
}

export function silence(request) {
  const reply = host("silence", { request: JSON.parse(JSON.stringify(request)) });
  return new Promise(resolve => later(() => resolve(reply.value)));
}

const METHODS = ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT"];
const REQUEST_DEFAULTS = [["redirect", "follow"], ["credentials", "same-origin"], ["mode", "cors"], ["cache", "default"]];

class Response {
  #body;
  #used = false;
  constructor(body = null, init = {}) {
    this.#body = body === null || body === undefined ? "" : String(body);
    this.status = init.status === undefined ? 200 : init.status;
    this.statusText = init.statusText === undefined ? "" : String(init.statusText);
    this.headers = new Headers(init.headers);
    this.ok = this.status >= 200 && this.status <= 299;
    this.redirected = false;
    this.type = "default";
    this.url = "";
  }
  get bodyUsed() { return this.#used; }
  #take() {
    if (this.#used) return Promise.reject(new TypeError("Body is unusable: Body has already been read"));
    this.#used = true;
    return Promise.resolve(this.#body);
  }
  text() { return this.#take(); }
  json() { return this.#take().then(text => JSON.parse(text)); }
  arrayBuffer() { return this.#take().then(text => new TextEncoder().encode(text).buffer); }
  clone() {
    if (this.#used) throw new TypeError("Response.clone: Body has already been consumed.");
    const copy = new Response(this.#body, this);
    copy.type = this.type;
    copy.url = this.url;
    return copy;
  }
}

function fetch(input, init = undefined) {
  const url = new URL(String(input && typeof input === "object" && "url" in input ? input.url : input)).href;
  const options = init ?? {};
  let method = options.method === undefined ? "GET" : String(options.method);
  if (METHODS.includes(method.toUpperCase())) method = method.toUpperCase();
  const body = options.body ?? null;
  if (body !== null && typeof body !== "string") throw new TypeError("the recording host takes text bodies");
  const entry = { method, url, headers: [...new Headers(options.headers)], body };
  for (const [key, fallback] of REQUEST_DEFAULTS) {
    if (options[key] !== undefined && options[key] !== fallback) entry[key] = options[key];
  }
  if (options.signal != null) entry.signal = options.signal.aborted ? "aborted" : "pending";
  const reply = host("fetch", entry);
  return new Promise(resolve => later(() => {
    const response = new Response(reply.body, reply);
    response.url = url;
    response.type = "basic";
    resolve(response);
  }));
}

const timers = new Set();
let nextTimer = 0;

function setTimeout(callback, delay, ...args) {
  if (typeof callback !== "function") throw new TypeError("Timer callback requires a function");
  const id = ++nextTimer;
  let milliseconds = Number(delay ?? 0) | 0;
  if (milliseconds < 0) milliseconds = 0;
  const reply = host("timer.schedule", { id, delay: milliseconds });
  timers.add(id);
  if (reply.fire) later(() => { if (timers.delete(id)) callback(...args); });
  return id;
}

function clearTimeout(id) {
  if (!timers.delete(id)) return;
  host("timer.cancel", { id });
}

let nextSocket = 0;
const socketEvents = new Map();

function openSocket(url, protocols) {
  let parsed = new URL(String(url));
  // ibex3's URL keeps `href` when `protocol` is set, so the scheme is swapped in the text.
  if (parsed.protocol === "http:" || parsed.protocol === "https:") parsed = new URL("ws" + parsed.href.slice(4));
  if (parsed.protocol !== "ws:" && parsed.protocol !== "wss:") throw new SyntaxError("Expected a WebSocket URL");
  const id = ++nextSocket;
  const listed = protocols === undefined ? [] : typeof protocols === "string" ? [protocols] : [...protocols];
  const entry = { socket: id, url: parsed.href };
  if (listed.length) entry.protocols = listed;
  const reply = host("socket.open", entry);
  return {
    id, url: parsed.href,
    events(listener) {
      socketEvents.set(id, listener);
      later(() => listener({ type: "open" }));
      for (const data of reply.messages ?? []) later(() => listener({ type: "message", data }));
    },
  };
}

function sendSocket(id, text) {
  const reply = host("socket.send", { socket: id, text });
  const listener = socketEvents.get(id);
  for (const data of reply.messages ?? []) later(() => listener({ type: "message", data }));
}

function closeSocket(id, code, reason) {
  host("socket.close", { socket: id, code, reason });
  const listener = socketEvents.get(id);
  later(() => listener({ type: "close", code, reason }));
}

class WebSocket {
  static CONNECTING = 0;
  static OPEN = 1;
  static CLOSING = 2;
  static CLOSED = 3;
  #id;
  #state = 0;
  onopen = null;
  onmessage = null;
  onclose = null;
  onerror = null;
  bufferedAmount = 0;
  binaryType = "arraybuffer";
  constructor(url, protocols) {
    const opened = openSocket(url, protocols);
    this.url = opened.url;
    this.#id = opened.id;
    opened.events(event => {
      if (event.type === "open" && this.#state === 0) {
        this.#state = 1;
        this.onopen?.({ type: "open" });
      } else if (event.type === "message" && this.#state === 1) {
        this.onmessage?.({ type: "message", data: event.data });
      } else if (event.type === "close") {
        this.#state = 3;
        this.onclose?.({ type: "close", code: event.code, reason: event.reason, wasClean: true });
      }
    });
  }
  get readyState() { return this.#state; }
  send(message) {
    if (this.#state !== 1) throw new TypeError("WebSocket is not open");
    if (typeof message !== "string") throw new TypeError("WebSocket requires a text frame");
    sendSocket(this.#id, message);
  }
  close(code = undefined, reason = "") {
    if (code !== undefined && code !== 1000 && !(code >= 3000 && code <= 4999)) {
      throw new TypeError("Invalid WebSocket close code");
    }
    if (this.#state >= 2) return;
    this.#state = 2;
    closeSocket(this.#id, code === undefined ? 1005 : code, String(reason));
  }
}

if (UNITS.includes("Fetch")) {
  globalThis.fetch = fetch;
  globalThis.Response = Response;
}
if (UNITS.includes("Timers")) {
  globalThis.setTimeout = setTimeout;
  globalThis.clearTimeout = clearTimeout;
}
if (UNITS.includes("WebSocket")) globalThis.WebSocket = WebSocket;
