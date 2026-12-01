// Draw the family of programs over the fetch family of globals and record,
// under node, what each program logs and what it sends.
//
// node js/conformance/family.mjs
//
// A program is the body of an async function. It writes every observable to
// a log, in order: values, the class, name and message of what is thrown,
// the order of events, and microtasks against host tasks. Its host is a
// script: each entry is one host event at a virtual time (a response head,
// a chunk, the end of a body, a failure, a demand for the next chunk of a
// request body, a socket's opening, frame or close). Time is virtual: the
// program's timers and the script share one clock, and the recorder runs
// whichever is due next, then lets the turn's microtasks finish.
//
// The classes are node's own: EventTarget, Event, AbortController,
// AbortSignal, Request, Response, Headers, ReadableStream, fetch and
// WebSocket. Only the transport is scripted, below node's fetch and
// WebSocket, so an abort reaches it as a cancellation the recorder writes
// down. Each line of traces/family.jsonl holds one program: its text, its
// script, the log node gave and the requests node sent.
import { createHash } from "node:crypto";
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { Duplex } from "node:stream";
import { fileURLToPath } from "node:url";
import { draw } from "./family-programs.mjs";

const directory = dirname(fileURLToPath(import.meta.url));
const AsyncFunction = (async () => {}).constructor;
const flush = async () => { for (let i = 0; i < 4; ++i) await new Promise(resolve => setImmediate(resolve)); };
const hex = bytes => Buffer.from(bytes).toString("hex");
// Headers node's transport adds to what the program set.
const ADDED = new Set(["accept", "accept-language", "accept-encoding", "sec-fetch-mode", "user-agent", "content-length",
  "pragma", "cache-control", "sec-websocket-key", "sec-websocket-version", "sec-websocket-extensions", "transfer-encoding",
  "connection", "upgrade"]);
const TIMEOUT = ["TimeoutError", "The operation was aborted due to timeout"];

let current = null;

class Run {
  constructor(script, late) {
    this.script = script.map(event => ({ ...event }));
    // A late host's event due at a timer's instant comes after the timer.
    this.late = late;
    this.now = 0;
    this.order = 0;
    this.timers = new Map();
    this.nextTimer = 0;
    this.records = [];
    this.fetches = [];
    this.sockets = [];
  }
  setTimeout = (callback, delay = 0, ...args) => {
    const id = ++this.nextTimer;
    let milliseconds = Number(delay) | 0;
    if (milliseconds < 0) milliseconds = 0;
    this.timers.set(id, { due: this.now + milliseconds, order: this.order++, run: () => callback(...args) });
    return id;
  };
  clearTimeout = id => { this.timers.delete(id); };

  // One transfer handed to the transport by node's fetch or WebSocket.
  dispatch(opts, handler) {
    const socket = opts.upgrade === "websocket";
    const list = socket ? this.sockets : this.fetches;
    const transfer = { id: list.length + 1, opts, handler, socket, over: false, cancelled: false };
    list.push(transfer);
    handler.onConnect(reason => this.cancel(transfer, reason));
    const url = opts.origin + opts.path;
    if (socket) {
      this.records.push({ op: "socket.open", socket: transfer.id, url: url.replace(/^http/, "ws") });
      return true;
    }
    const pairs = Array.isArray(opts.headers)
      ? opts.headers.reduce((all, item, i) => (i % 2 ? all[all.length - 1].push(String(item)) : all.push([String(item)]), all), [])
      : Object.entries(opts.headers ?? {});
    const headers = pairs.map(([name, value]) => [name.toLowerCase(), String(value)])
      .filter(([name]) => !ADDED.has(name)).sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
    const record = { op: "fetch", fetch: transfer.id, method: opts.method, url, headers, body: null };
    this.records.push(record);
    if (opts.body != null) {
      const fixed = pairs.some(([name]) => name.toLowerCase() === "content-length");
      transfer.body = opts.body[Symbol.asyncIterator]();
      if (fixed) {
        record.body = "";
        const drain = () => transfer.body.next().then(step => {
          if (!step.done) { record.body += hex(step.value); return drain(); }
        }, () => {});
        drain();
      } else {
        record.body = "stream";
        this.pull(transfer);
      }
    }
    return true;
  }
  // The transport takes the next chunk of a streamed request body.
  pull(transfer) {
    transfer.body.next().then(step => {
      if (transfer.cancelled) return;
      this.records.push(step.done ? { op: "fetch.write", fetch: transfer.id, end: true }
        : { op: "fetch.write", fetch: transfer.id, hex: hex(step.value) });
      transfer.sent = step.done;
    }, () => {});
  }
  // A transport answers an abort by failing the transfer with its reason.
  cancel(transfer, reason) {
    if (transfer.cancelled || transfer.over) return;
    transfer.cancelled = true;
    if (!transfer.socket) this.records.push({ op: "fetch.cancel", fetch: transfer.id });
    else if (!transfer.wire) this.records.push({ op: "socket.abandon", socket: transfer.id });
    if (!transfer.wire) transfer.handler.onError(reason ?? new DOMException("The operation was aborted.", "AbortError"));
  }

  // A frame the program's socket wrote: client frames are masked.
  frames(transfer, chunk) {
    transfer.inbox = Buffer.concat([transfer.inbox ?? Buffer.alloc(0), chunk]);
    for (;;) {
      const box = transfer.inbox;
      if (box.length < 2) return;
      let length = box[1] & 127, at = 2;
      if (length === 126) { if (box.length < 4) return; length = box.readUInt16BE(2); at = 4; }
      if (box.length < at + 4 + length) return;
      const mask = box.subarray(at, at + 4);
      const payload = Buffer.from(box.subarray(at + 4, at + 4 + length)).map((byte, i) => byte ^ mask[i % 4]);
      transfer.inbox = box.subarray(at + 4 + length);
      const opcode = box[0] & 15;
      if (opcode === 1) this.records.push({ op: "socket.send", socket: transfer.id, text: payload.toString("utf8") });
      else if (opcode === 2) this.records.push({ op: "socket.send", socket: transfer.id, hex: hex(payload) });
      else if (opcode === 8 && !transfer.closing) {
        transfer.closing = true;
        const code = payload.length >= 2 ? payload.readUInt16BE(0) : 1005;
        this.records.push({ op: "socket.close", socket: transfer.id, code, reason: payload.subarray(2).toString("utf8") });
      }
    }
  }

  // One scripted host event.
  deliver(event) {
    const transfer = (event.socket ? this.sockets : this.fetches)[(event.socket ?? event.fetch) - 1];
    if (!transfer || transfer.cancelled || transfer.over) return;
    const { handler } = transfer;
    if (event.socket) return this.socketEvent(transfer, event);
    if (event.head) {
      const raw = event.head.headers.flatMap(([name, value]) => [Buffer.from(name), Buffer.from(value)]);
      transfer.started = true;
      handler.onResponseStarted?.();
      handler.onHeaders(event.head.status, raw, () => {}, event.head.statusText ?? "");
    } else if (event.chunk !== undefined && transfer.started) {
      handler.onData(Buffer.from(event.chunk, "hex"));
    } else if (event.end && transfer.started) {
      transfer.over = true;
      handler.onComplete([]);
    } else if (event.fail) {
      transfer.over = true;
      handler.onError(new Error(event.fail));
    } else if (event.want && transfer.body && !transfer.sent) {
      this.pull(transfer);
    }
  }
  socketEvent(transfer, event) {
    const frame = (opcode, payload) => Buffer.concat([Buffer.from([0x80 | opcode, payload.length]), payload]);
    if (event.open && !transfer.wire) {
      const key = transfer.opts.headers["sec-websocket-key"];
      const accept = createHash("sha1").update(key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest("base64");
      const run = this;
      transfer.wire = new Duplex({ read() {}, write(chunk, _, done) { run.frames(transfer, chunk); done(); } });
      const raw = ["upgrade", "websocket", "connection", "upgrade", "sec-websocket-accept", accept].map(text => Buffer.from(text));
      transfer.handler.onUpgrade(101, raw, transfer.wire);
    } else if (event.fail && !transfer.wire) {
      transfer.over = true;
      transfer.handler.onError(new Error(event.fail));
    } else if (!transfer.wire) {
      return;
    } else if (event.text !== undefined) {
      transfer.wire.push(frame(1, Buffer.from(event.text, "utf8")));
    } else if (event.binary !== undefined) {
      transfer.wire.push(frame(2, Buffer.from(event.binary, "hex")));
    } else if (event.close) {
      // The server's close frame: its own, or the echo of the program's.
      const [code, reason] = event.close;
      const body = code === undefined ? Buffer.alloc(0) : Buffer.concat([Buffer.from([code >> 8, code & 255]), Buffer.from(reason, "utf8")]);
      if (!transfer.closing) transfer.closing = true;
      transfer.over = true;
      transfer.wire.push(frame(8, body));
      setImmediate(() => transfer.wire.destroy());
    }
  }

  next() {
    let timer = null;
    for (const [id, entry] of this.timers) {
      if (timer === null || entry.due < timer.due || (entry.due === timer.due && entry.order < timer.order)) timer = { id, ...entry };
    }
    const event = this.script[0];
    if (event && (timer === null || (this.late ? event.at < timer.due : event.at <= timer.due))) {
      this.script.shift();
      this.now = Math.max(this.now, event.at);
      return () => this.deliver(event);
    }
    if (timer === null) return null;
    this.timers.delete(timer.id);
    this.now = timer.due;
    return timer.run;
  }
}

globalThis[Symbol.for("undici.globalDispatcher.1")] = { dispatch: (opts, handler) => current.dispatch(opts, handler) };
process.on("uncaughtException", error => {
  if (current === null) throw error;
  current.records.push({ op: "report", text: `${error?.constructor?.name}/${error?.name}: ${error?.message}` });
});

// The reference's own timeout runs on the real clock. Read the reason it
// gives once, then stand in a timeout on the recorded virtual clock that
// aborts with the same reason.
{
  const real = AbortSignal.timeout(1);
  const awake = setInterval(() => {}, 1000);
  await new Promise(resolve => real.addEventListener("abort", resolve));
  clearInterval(awake);
  const reason = real.reason;
  if (!(reason instanceof DOMException) || reason.name !== TIMEOUT[0] || reason.message !== TIMEOUT[1] || reason.code !== 23) {
    throw new Error(`the reference's timeout reason moved: ${reason?.name}: ${reason?.message}`);
  }
  AbortSignal.timeout = function timeout(milliseconds) {
    const controller = new AbortController();
    current.setTimeout(() => controller.abort(new DOMException(TIMEOUT[1], TIMEOUT[0])), milliseconds);
    return controller.signal;
  };
}

async function record(program) {
  const made = await recordOne(program, program.body);
  return program.twin ? { ...made, twin: await recordOne(program, program.twin).then(twin => ({ log: twin.log, host: twin.host })) } : made;
}

async function recordOne(program, text) {
  const run = current = new Run(program.script, Boolean(program.late));
  const body = `${program.prelude}\n${text}\nreturn out;`;
  let log, failure, settled = false;
  new AsyncFunction("setTimeout", "clearTimeout", body)(run.setTimeout, run.clearTimeout)
    .then(value => { log = value; settled = true; }, error => { failure = error; settled = true; });
  await flush();
  for (let step = run.next(); step; step = run.next()) {
    step();
    await flush();
  }
  if (!settled) failure = new Error("pending when the script and the clock ran out");
  if (failure) throw new Error(`${program.name}: ${failure?.stack ?? failure}\n${body}`);
  return { name: program.name, kind: program.kind, prelude: program.prelude, body: program.body, script: program.script, log, host: run.records,
    ...(program.late ? { late: true } : {}) };
}

const programs = draw();
const lines = [];
const kinds = new Map();
for (const program of programs) {
  // A failure of the recorder itself is not a program's report.
  const line = await record(program).catch(error => {
    console.error(error);
    process.exit(1);
  });
  kinds.set(line.kind, (kinds.get(line.kind) ?? 0) + 1);
  lines.push(JSON.stringify(line) + "\n");
}
if (process.argv.includes("--print")) {
  for (const line of lines) {
    const entry = JSON.parse(line);
    console.log(`--- ${entry.name}\n${entry.body}\n${JSON.stringify(entry.script)}\n${entry.log.join("\n")}\n${entry.host.map(item => JSON.stringify(item)).join("\n")}`);
  }
} else {
  writeFileSync(join(directory, "traces/family.jsonl"), lines.join(""));
}
console.log(`node ${process.version}\t${programs.length} programs\t${[...kinds].map(([kind, n]) => `${kind} ${n}`).join(", ")}`);
process.exitCode = 0;
setImmediate(() => process.exit());
