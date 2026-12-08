// Record what each pinned package sends, under node, as the fixture's trace.
//
// node --experimental-vm-modules js/conformance/trace.mjs <bundles> [<name>...]
//
// Each bundle runs in a fresh context whose globals are the language's own
// and the platform units the VM links for that fixture, with code generation
// from strings disabled as in the VM. The network, timers, sockets and the
// console are a recording host fed the matrix's `host_replies`; the URL,
// header, request and response classes are node's own. Every request is
// written in full, in order, with the reply the host gave, to
// traces/<name>.jsonl, and the reference answer is compared with the matrix.
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { format } from "node:util";
import vm from "node:vm";
import { installIntlRecorder } from "./intl-census.mjs";

const directory = dirname(fileURLToPath(import.meta.url));
const toml = name => JSON.parse(execFileSync("bun", ["-e",
  `console.log(JSON.stringify(require(${JSON.stringify(join(directory, name))})))`]));
const matrix = toml("matrix.toml");
const platform = toml("platform.toml");
const ledger = new Map(readFileSync(join(directory, "tests/sdk/ledger.tsv"), "utf8").trim().split("\n")
  .map(line => line.split("\t")).map(([name, stage, units]) => [name, { stage, units: units ? units.split(",") : null }]));
const census = process.argv.includes("--intl-census");
const [bundles, ...only] = process.argv.slice(2).filter(arg => arg !== "--intl-census");
const flush = () => new Promise(resolve => setImmediate(resolve));

// The VM's session inputs for every fixture: the clock reads 0 and
// Math.random draws the ChaCha20 stream of a zero key and nonce.
process.env.TZ = "UTC";
function chacha(position) {
  const rotate = (v, n) => (v << n | v >>> (32 - n)) >>> 0;
  const quarter = (x, a, b, c, d) => {
    x[a] = (x[a] + x[b]) >>> 0; x[d] = rotate(x[d] ^ x[a], 16);
    x[c] = (x[c] + x[d]) >>> 0; x[b] = rotate(x[b] ^ x[c], 12);
    x[a] = (x[a] + x[b]) >>> 0; x[d] = rotate(x[d] ^ x[a], 8);
    x[c] = (x[c] + x[d]) >>> 0; x[b] = rotate(x[b] ^ x[c], 7);
  };
  const block = Math.floor(position / 8);
  const state = new Array(16).fill(0);
  [0x61707865, 0x3320646e, 0x79622d32, 0x6b206574].forEach((v, i) => { state[i] = v; });
  state[12] = block >>> 0;
  state[13] = Math.floor(block / 2 ** 32) >>> 0;
  const x = state.slice();
  for (let round = 0; round < 10; ++round) {
    for (let i = 0; i < 4; ++i) quarter(x, i, 4 + i, 8 + i, 12 + i);
    for (let i = 0; i < 4; ++i) quarter(x, i, 4 + (i + 1) % 4, 8 + (i + 2) % 4, 12 + (i + 3) % 4);
  }
  const i = (position % 8) * 2;
  const low = (x[i] + state[i]) >>> 0;
  const high = (x[i + 1] + state[i + 1]) >>> 0;
  return (high * 2 ** 21 + (low >>> 11)) / 2 ** 53;
}

const GLUE = String.raw`
const host = globalThis.__host;
delete globalThis.__host;
{
  let draws = 0;
  Math.random = function random() { return host.random(draws++); };
  const RealDate = Date;
  RealDate.now = function now() { return 0; };
  globalThis.Date = new Proxy(RealDate, {
    construct(target, args, newTarget) { return Reflect.construct(target, args.length ? args : [0], newTarget); },
    apply() { return new RealDate(0).toString(); },
  });
}
if (host.units.has("Console")) {
  const console = {};
  for (const level of ["debug", "info", "log", "warn", "error"]) {
    console[level] = (...values) => host.console(level, values);
  }
  globalThis.console = console;
}
if (host.units.has("Fetch")) {
  globalThis.fetch = (input, init) => host.fetch(input, init);
  globalThis.Headers = host.Headers;
  globalThis.Response = host.Response;
}
if (host.units.has("Url")) {
  globalThis.URL = host.URL;
  globalThis.URLSearchParams = host.URLSearchParams;
}
if (host.units.has("TextEncoding")) {
  globalThis.TextEncoder = class TextEncoder {
    get encoding() { return "utf-8"; }
    encode(text = "") { return new Uint8Array(host.encode(String(text))); }
  };
  globalThis.TextDecoder = class TextDecoder {
    #decoder;
    constructor(label = "utf-8", options = {}) { this.#decoder = host.decoder(label, options); }
    get encoding() { return this.#decoder.encoding; }
    get fatal() { return this.#decoder.fatal; }
    get ignoreBOM() { return this.#decoder.ignoreBOM; }
    decode(input, options) {
      if (input !== undefined && !(input instanceof ArrayBuffer) && !ArrayBuffer.isView(input)) {
        throw new TypeError("TextDecoder requires a byte buffer");
      }
      const view = input === undefined ? [] : input instanceof ArrayBuffer ? new Uint8Array(input) :
        new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
      return this.#decoder.decode(Array.from(view), options);
    }
  };
}
if (host.units.has("Timers")) {
  globalThis.setTimeout = (callback, delay, ...args) => host.setTimeout(callback, delay, args);
  globalThis.clearTimeout = id => host.clearTimeout(id);
}
if (host.units.has("WebSocket")) {
  const sockets = host.sockets;
  globalThis.WebSocket = class WebSocket {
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
      const opened = sockets.open(url, protocols);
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
      sockets.send(this.#id, message);
    }
    close(code = undefined, reason = "") {
      if (code !== undefined && code !== 1000 && !(code >= 3000 && code <= 4999)) {
        throw new TypeError("Invalid WebSocket close code");
      }
      if (this.#state >= 2) return;
      this.#state = 2;
      sockets.close(this.#id, code === undefined ? 1005 : code, String(reason));
    }
  };
}
`;

class Host {
  constructor(name, replies, units) {
    this.name = name;
    this.replies = replies.map(line => JSON.parse(line));
    this.units = units;
    this.trace = [];
    this.queue = [];
    this.timers = new Map();
    this.nextTimer = 0;
    this.nextSocket = 0;
    this.socketEvents = new Map();
  }
  take(op) {
    const reply = this.replies.shift();
    if (!reply || reply.op !== op) throw new Error(`${this.name}: ${op} has no recorded reply (next ${reply?.op})`);
    const { op: _, ...rest } = reply;
    return rest;
  }
  later(effect) { this.queue.push(effect); }
  record(entry) { this.trace.push(entry); return entry; }
  context() {
    const host = this;
    return {
      units: new Set(host.units),
      random: chacha,
      console(level, values) {
        host.record({ op: "console", level, text: format(...values) });
      },
      fetch(input, init) {
        const request = new Request(input, init);
        const body = init?.body ?? null;
        if (body !== null && typeof body !== "string") throw new TypeError("the recording host takes text bodies");
        const entry = { op: "fetch", method: request.method, url: request.url, headers: [...request.headers], body };
        for (const [key, fallback] of [["redirect", "follow"], ["credentials", "same-origin"], ["mode", "cors"], ["cache", "default"]]) {
          if (request[key] !== fallback) entry[key] = request[key];
        }
        if (init?.signal != null) entry.signal = init.signal.aborted ? "aborted" : "pending";
        entry.reply = host.take("fetch");
        host.record(entry);
        // A response as node's fetch returns one from the network.
        return new Promise(resolve => host.later(() => {
          const response = new Response(entry.reply.body, entry.reply);
          Object.defineProperties(response, { url: { value: request.url }, type: { value: "basic" } });
          resolve(response);
        }));
      },
      Headers, Response, URL, URLSearchParams,
      encode: text => Array.from(new TextEncoder().encode(text)),
      decoder(label, options) {
        const decoder = new TextDecoder(label, options);
        return {
          encoding: decoder.encoding, fatal: decoder.fatal, ignoreBOM: decoder.ignoreBOM,
          decode: (bytes, options) => decoder.decode(new Uint8Array(bytes), options),
        };
      },
      setTimeout(callback, delay, args) {
        if (typeof callback !== "function") throw new TypeError("Timer callback requires a function");
        const id = ++host.nextTimer;
        let milliseconds = Number(delay ?? 0) | 0;
        if (milliseconds < 0) milliseconds = 0;
        const entry = host.record({ op: "timer.schedule", id, delay: milliseconds, reply: host.take("timer.schedule") });
        host.timers.set(id, true);
        if (entry.reply.fire) host.later(() => { if (host.timers.delete(id)) callback(...args); });
        return id;
      },
      clearTimeout(id) {
        if (!host.timers.delete(id)) return;
        host.record({ op: "timer.cancel", id });
      },
      sockets: {
        open(url, protocols) {
          const parsed = new URL(String(url));
          if (parsed.protocol === "http:") parsed.protocol = "ws:";
          if (parsed.protocol === "https:") parsed.protocol = "wss:";
          if (parsed.protocol !== "ws:" && parsed.protocol !== "wss:") throw new SyntaxError("Expected a WebSocket URL");
          const id = ++host.nextSocket;
          const listed = protocols === undefined ? [] : typeof protocols === "string" ? [protocols] : [...protocols];
          const entry = { op: "socket.open", socket: id, url: parsed.href };
          if (listed.length) entry.protocols = listed;
          entry.reply = host.take("socket.open");
          host.record(entry);
          return {
            id, url: parsed.href,
            events(listener) {
              host.socketEvents.set(id, listener);
              host.later(() => listener({ type: "open" }));
              for (const data of entry.reply.messages ?? []) host.later(() => listener({ type: "message", data }));
            },
          };
        },
        send(id, text) {
          const entry = host.record({ op: "socket.send", socket: id, text, reply: host.take("socket.send") });
          const listener = host.socketEvents.get(id);
          for (const data of entry.reply.messages ?? []) host.later(() => listener({ type: "message", data }));
        },
        close(id, code, reason) {
          host.record({ op: "socket.close", socket: id, code, reason });
          const listener = host.socketEvents.get(id);
          host.later(() => listener({ type: "close", code, reason }));
        },
      },
      silence(request) {
        const entry = host.record({ op: "silence", request: JSON.parse(JSON.stringify(request)), reply: host.take("silence") });
        return new Promise(resolve => host.later(() => resolve(entry.reply.value)));
      },
    };
  }
}

const PLATFORM = ["Console", "Fetch", "Url", "TextEncoding", "Timers", "WebSocket"];

async function record(fixture, platformUnits, observeIntl = false) {
  const row = ledger.get(fixture.name);
  const linked = platformUnits !== undefined || row?.units?.length > 0;
  const units = platformUnits ?? (linked ? row.units.filter(unit => PLATFORM.includes(unit)) : PLATFORM);
  const host = new Host(fixture.name, fixture.host_replies ?? [], units);
  const context = vm.createContext({}, { codeGeneration: { strings: false, wasm: false } });
  for (const name of ["WebAssembly", "SharedArrayBuffer", "Atomics", "FinalizationRegistry", "WeakRef"]) {
    delete context[name];
  }
  if (!census && linked && !row?.units.includes("Intl")) vm.runInContext("delete globalThis.Intl", context);
  context.__host = host.context();
  vm.runInContext(GLUE, context);
  const events = [];
  let phase = "load";
  if (observeIntl) {
    const install = vm.runInContext(`(${installIntlRecorder})`, context);
    install(event => events.push({ phase, ...event }));
  }
  const source = fixture.source ?? readFileSync(join(bundles, fixture.name + ".mjs"), "utf8");
  const modules = new Map();
  const make = (identifier, text) => new vm.SourceTextModule(text, { identifier, context });
  const bell = new vm.SyntheticModule(["silence"], function () {
    this.setExport("silence", vm.runInContext("(silence => request => silence(request))", context)(host.context().silence));
  }, { identifier: "@fixture/bell", context });
  const wrapper = make("fixture.mjs", `import * as sdk from "./bundle.mjs";
async function fixtureOperation() { ${fixture.operation} }
export async function runFixture() { return JSON.stringify(await fixtureOperation()); }`);
  modules.set("./bundle.mjs", make("bundle.mjs", source));
  modules.set("@fixture/bell", bell);
  await wrapper.link(specifier => {
    const module = modules.get(specifier);
    if (!module) throw new Error(`${fixture.name}: unresolved ${specifier}`);
    return module;
  });
  let answer, failure;
  try {
    await wrapper.evaluate();
    phase = "operation";
    let settled = false;
    wrapper.namespace.runFixture().then(value => { answer = value; settled = true; },
      error => { failure = error; settled = true; });
    await flush();
    while (!settled && host.queue.length) {
      host.queue.shift()();
      await flush();
    }
    if (!settled) failure = new Error("pending with no recorded completion");
  } catch (error) {
    failure = error;
  }
  if (host.replies.length && !failure) failure = new Error(`unspent reply ${JSON.stringify(host.replies[0])}`);
  return { host, answer, failure, events };
}

if (census) {
  let mismatches = 0;
  for (const fixture of matrix.bundle) {
    if (only.length && !only.includes(fixture.name)) continue;
    const control = await record(fixture);
    const observed = await record(fixture, undefined, true);
    const outcome = ({ host, answer, failure }) =>
      JSON.stringify({ answer, error: failure && [failure.name, failure.message], trace: host.trace });
    if (outcome(control) !== outcome(observed)) {
      mismatches++;
      console.error(`${fixture.name}: instrumentation changed the reference outcome`);
    }
    console.log(JSON.stringify({ bundle: fixture.name, answer: observed.answer,
      error: observed.failure && [observed.failure.name, observed.failure.message], events: observed.events }));
  }
  process.exitCode = mismatches ? 1 : 0;
} else {
const out = join(directory, "traces");
mkdirSync(out, { recursive: true });
let differ = 0;
for (const fixture of matrix.bundle) {
  if (only.length && !only.includes(fixture.name)) continue;
  const { host, answer, failure } = await record(fixture);
  const text = host.trace.map(entry => JSON.stringify(entry) + "\n").join("");
  writeFileSync(join(out, fixture.name + ".jsonl"), text);
  const verdict = failure ? `refused: ${failure?.name}: ${failure?.message}` : answer === fixture.answer ? "equal" : `differs: ${answer}`;
  if (verdict !== "equal") differ += 1;
  console.log(`${fixture.name}\t${host.trace.length} events\t${Buffer.byteLength(text)} bytes\t${verdict}`);
}
for (const fixture of platform.case) {
  const name = "platform-" + fixture.name;
  if (only.length && !only.includes(name)) continue;
  const units = [fixture.unit, ...(fixture.unit === "Fetch" || fixture.unit === "WebSocket" ? ["Url"] : [])];
  const { host, answer, failure } = await record({ ...fixture, name, source: "export const available = true;" }, units);
  const text = host.trace.map(entry => JSON.stringify(entry) + "\n").join("");
  writeFileSync(join(out, name + ".jsonl"), text);
  const verdict = failure ? `refused: ${failure?.name}: ${failure?.message}` : answer === fixture.answer ? "equal" : `differs: ${answer}`;
  if (verdict !== "equal") differ += 1;
  console.log(`${name}\t${host.trace.length} events\t${Buffer.byteLength(text)} bytes\t${verdict}`);
}
if (differ) console.log(`${differ} answers differ from the matrix`);
}
