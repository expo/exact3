// The drawn family: programs over EventTarget, AbortSignal, Request,
// Response, fetch and WebSocket, each with the script of its host.
//
// A program's main flow is a list of steps, one every ten virtual
// milliseconds. Host events fall between steps (at five past, three and
// seven past when two share a gap) and a program's own timeouts at two or
// eight past, so no two things are due at one instant and the order of a
// program's acts against its host's replies is the draw, not an accident.
// A generator draws which acts run, in which order and at which step, and
// in which gap each reply, chunk, frame or failure arrives.

function generator(seed) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const int = (r, n) => Math.floor(r() * n);
const pick = (r, list) => list[int(r, list.length)];
const chance = (r, p) => r() < p;

const BASE = `const out = [];
const log = (...parts) => { out.push(parts.join(" ")); };
const show = e => e !== null && typeof e === "object" && "message" in e ? e.constructor.name + "/" + e.name + ": " + e.message : typeof e === "string" ? JSON.stringify(e) : String(e);`;
const HELPERS = [
  ["hex(", `const hex = b => Array.from(b instanceof ArrayBuffer ? new Uint8Array(b) : new Uint8Array(b.buffer, b.byteOffset, b.byteLength), x => (x < 16 ? "0" : "") + x.toString(16)).join("");`],
  ["sleep(", `const sleep = ms => new Promise(done => setTimeout(done, ms));`],
  ["attempt(", `const attempt = (label, f) => { try { const v = f(); log(label, v === undefined ? "ok" : v); } catch (e) { log(label, "threw", show(e)); } };`],
  ["read(", `const read = async (name, body, how) => { try { const v = await (how === "text" ? body.text() : how === "json" ? body.json() : how === "bytes" ? body.bytes() : body.arrayBuffer()); log(name, how, how === "text" || how === "json" ? JSON.stringify(v) : v.constructor.name + ":" + hex(v), body.bodyUsed); } catch (e) { log(name, how, "rejected", e.constructor.name === "SyntaxError" ? "SyntaxError" : show(e), body.bodyUsed); } };`],
];

function program(kind, index, lines, script = []) {
  const body = lines.join("\n");
  const uses = body.includes("read(") ? body + " hex(" : body;
  const prelude = [BASE, ...HELPERS.filter(([use]) => uses.includes(use)).map(([, text]) => text)].join("\n");
  return { name: `${kind}-${index}`, kind, prelude, body, script };
}

const REASONS = ["", `"why"`, `new Error("boom")`, "0", "undefined", "null"];

function events(r, index) {
  // The reference runs a listener added during a dispatch in that dispatch
  // when the walk has not reached the end of its list; the line that says
  // so is marked, and compared as an intended difference.
  const lines = [`const t = new EventTarget();`, `let adding = null; const added = {};`,
    `const late = e => log(e === adding ? "late in the adding dispatch" : "late", e.type);`];
  const n = 2 + int(r, 3);
  for (let i = 0; i < n; ++i) {
    const kind = pick(r, ["plain", "plain", "object", "throws", "removes", "adds", "stops", "prevents", "self"]);
    const other = int(r, n);
    const effect = {
      plain: "", object: "",
      throws: ` throw new Error("L${i} failed");`,
      removes: ` t.removeEventListener(e.type, L${other});`,
      adds: ` if (!added[e.type]) { added[e.type] = true; adding = e; } t.addEventListener(e.type, late);`,
      stops: ` e.stopImmediatePropagation();`,
      prevents: ` e.preventDefault(); log("L${i} prevented", e.defaultPrevented);`,
      self: ` t.removeEventListener(e.type, L${i});`,
    }[kind];
    lines.push(kind === "object"
      ? `const L${i} = { handleEvent(e) { log("L${i}", e.type, this === L${i}, e.target === t); log("L${i} phase", e.currentTarget === t, e.eventPhase); } };`
      : `const L${i} = function (e) { log("L${i}", e.type, this === t, e.target === t); log("L${i} phase", e.currentTarget === t, e.eventPhase);${effect} };`);
  }
  const controllers = [];
  for (let k = 0, ops = 5 + int(r, 6); k < ops; ++k) {
    const i = int(r, n), type = pick(r, ["a", "b"]);
    const op = pick(r, ["add", "add", "add", "remove", "dispatch", "dispatch", "dispatch", "once", "capture", "signal", "abort"]);
    if (op === "add") lines.push(`t.addEventListener("${type}", L${i});`);
    else if (op === "once") lines.push(`t.addEventListener("${type}", L${i}, {once: true});`);
    else if (op === "capture") lines.push(`t.addEventListener("${type}", L${i}, ${pick(r, ["true", "{capture: true}"])});`);
    else if (op === "remove") lines.push(`t.removeEventListener("${type}", L${i}${pick(r, ["", "", ", {capture: true}"])});`);
    else if (op === "signal") {
      controllers.push(k);
      lines.push(`const c${k} = new AbortController();`, `t.addEventListener("${type}", L${i}, {signal: c${k}.signal});`);
    } else if (op === "abort" && controllers.length) lines.push(`c${pick(r, controllers)}.abort();`);
    else lines.push(`{ const e = new Event("${type}", {cancelable: ${chance(r, 0.5)}}); log("dispatch ${type}", t.dispatchEvent(e), e.defaultPrevented, e.currentTarget === null, e.eventPhase, e.type, e.cancelable); }`);
  }
  lines.push(`{ const e = new Event("a"); log("dispatch a", t.dispatchEvent(e)); }`, `{ const e = new Event("b", {cancelable: true}); log("dispatch b", t.dispatchEvent(e), e.defaultPrevented); }`);
  return program("events", index, lines);
}

function aborts(r, index) {
  const lines = [];
  const signals = [], controllers = [];
  const count = 2 + int(r, 3);
  for (let i = 0; i < count; ++i) {
    const kind = i === 0 ? "controller" : pick(r, ["controller", "controller", "aborted", "timeout", "any", "any"]);
    if (kind === "controller") {
      lines.push(`const c${i} = new AbortController(); const s${i} = c${i}.signal;`);
      controllers.push(i);
    } else if (kind === "aborted") {
      lines.push(`const s${i} = AbortSignal.abort(${pick(r, REASONS)});`);
    } else if (kind === "timeout") {
      lines.push(`const s${i} = AbortSignal.timeout(${10 * (1 + int(r, 4)) + pick(r, [2, 8])});`);
    } else {
      const sources = signals.filter(() => chance(r, 0.6));
      lines.push(`const s${i} = AbortSignal.any([${sources.join(", ")}]);`);
    }
    signals.push(`s${i}`);
    lines.push(`log("s${i}", s${i}.aborted, show(s${i}.reason));`);
    if (chance(r, 0.7)) lines.push(`s${i}.addEventListener("abort", e => log("s${i} listener", e.type, e.target === s${i}, show(s${i}.reason)));`);
    if (chance(r, 0.5)) lines.push(`s${i}.onabort = e => log("s${i} onabort", e.constructor.name, e.cancelable, s${i}.aborted);`);
    if (chance(r, 0.3)) lines.push(`s${i}.addEventListener("abort", () => log("s${i} once"), {once: true});`);
  }
  for (let step = 1, steps = 3 + int(r, 4); step <= steps; ++step) {
    lines.push(`await sleep(10); log("step ${step}");`);
    for (let k = 0, acts = 1 + int(r, 2); k < acts; ++k) {
      const act = pick(r, ["abort", "abort", "state", "state", "late", "probe", "same"]);
      const s = pick(r, signals);
      if (act === "abort") {
        const c = pick(r, controllers);
        lines.push(`c${c}.abort(${pick(r, REASONS)}); log("c${c} abort returned", s${c}.aborted);`);
      } else if (act === "state") {
        lines.push(`log("${s}", ${s}.aborted, show(${s}.reason)); attempt("${s} throwIfAborted", () => ${s}.throwIfAborted());`);
      } else if (act === "late") {
        const sources = signals.filter(() => chance(r, 0.5));
        lines.push(`{ const late = AbortSignal.any([${sources.join(", ")}]); log("late", late.aborted, show(late.reason)); late.addEventListener("abort", () => log("late listener ${step}", show(late.reason))); }`);
      } else if (act === "probe") {
        lines.push(`queueMicrotask(() => log("micro ${step}")); Promise.resolve().then(() => log("then ${step}")); setTimeout(() => log("task ${step}"), 0);`);
      } else {
        const other = pick(r, signals);
        lines.push(`log("${s} and ${other} share a reason", ${s}.aborted && ${s}.reason === ${other}.reason);`);
      }
    }
  }
  lines.push(`await sleep(60);`, ...signals.map(s => `log("${s} at the end", ${s}.aborted, show(${s}.reason));`));
  return program("abort", index, lines);
}

const TEXTS = [`"plain é"`, `'{"a":[1,2]}'`, `""`, `"\\ufeffmarked"`];
const BYTES = [`new Uint8Array([104, 105, 0, 255])`, `new Uint8Array([1, 2, 3, 4, 5]).subarray(1, 4)`, `new Uint8Array([123, 125]).buffer`,
  `new DataView(new Uint8Array([9, 195, 169, 9]).buffer, 1, 2)`];
const HEADERS = ["", `{"X-One": " 1 ", "accept-x": "a"}`, `[["x-two", "a"], ["X-Two", "b"]]`, `new Headers({"content-type": "application/x-thing"})`];
const READS = ["text", "json", "arrayBuffer", "bytes"];

function requests(r, index) {
  const lines = [`const c = new AbortController();`,
    `const describe = (name, q) => log(name, q.method, q.url, [...q.headers].map(p => p.join("=")).join("&"), q.bodyUsed, q.body === null, q.signal.aborted);`];
  const url = pick(r, [`"https://fixture.invalid/a?x=1"`, `new URL("https://fixture.invalid/b/../c#frag")`, `"https://fixture.invalid/d e"`]);
  const method = pick(r, ["", "", `"POST"`, `"put"`, `"DELETE"`, `"PATCH"`]);
  const body = method ? pick(r, ["", ...TEXTS, ...BYTES, `new URLSearchParams({a: "1 2", b: "é"})`]) : "";
  const init = [method && `method: ${method}`, body && `body: ${body}`, pick(r, HEADERS) && `headers: ${pick(r, HEADERS.slice(1))}`,
    pick(r, ["", `signal: c.signal`, `signal: AbortSignal.abort("gone")`])].filter(Boolean).join(", ");
  lines.push(`const q0 = new Request(${url}, {${init}});`, `describe("q0", q0);`);
  const names = ["q0"];
  for (let k = 1, acts = 3 + int(r, 4); k < acts; ++k) {
    const act = pick(r, ["read", "read", "clone", "wrap", "abort", "refuse", "state"]);
    const q = pick(r, names);
    if (act === "read") lines.push(`await read("${q}", ${q}, "${pick(r, READS)}");`);
    else if (act === "clone") {
      lines.push(`let q${k}; try { q${k} = ${q}.clone(); describe("q${k}", q${k}); log("own signal", q${k}.signal !== ${q}.signal); } catch (e) { log("clone threw", show(e)); q${k} = new Request("https://fixture.invalid/spare"); }`);
      names.push(`q${k}`);
    } else if (act === "wrap") {
      const change = pick(r, ["", `{method: "POST", headers: {"x-new": "1"}}`, `{body: "replaced", method: "POST"}`, `{signal: null}`]);
      lines.push(`let q${k}; try { q${k} = new Request(${q}${change && ", " + change}); describe("q${k}", q${k}); log("${q} after", ${q}.bodyUsed); } catch (e) { log("wrap threw", show(e)); q${k} = new Request("https://fixture.invalid/spare"); }`);
      names.push(`q${k}`);
    } else if (act === "abort") lines.push(`c.abort(${pick(r, REASONS)}); log("aborted", ${names.map(q => `${q}.signal.aborted`).join(", ")}, show(${q}.signal.reason));`);
    else if (act === "refuse") lines.push(pick(r, [
      `attempt("get with a body", () => new Request("https://fixture.invalid/", {body: "x"}).method);`,
      `attempt("head with a body", () => new Request("https://fixture.invalid/", {method: "HEAD", body: "x"}).method);`,
      `attempt("forbidden method", () => new Request("https://fixture.invalid/", {method: "TRACE"}).method);`,
      `attempt("method token", () => new Request("https://fixture.invalid/", {method: "a b"}).method);`,
      `attempt("lower case", () => new Request("https://fixture.invalid/", {method: "get"}).method);`,
      `try { new Request("https://fixture.invalid/", {signal: {aborted: true}}); log("signal type", "taken"); } catch (e) { log("signal type", e.constructor.name); }`,
    ]));
    else lines.push(`log("${q} state", ${q}.bodyUsed, ${q}.signal.aborted);`);
  }
  return program("request", index, lines);
}

function source(r, name) {
  const chunks = int(r, 4);
  const items = Array.from({ length: chunks }, (_, i) => `[${Array.from({ length: 1 + int(r, 3) }, (_, j) => 97 + 3 * i + j).join(", ")}]`);
  const last = pick(r, ["c.close();", "c.close();", `c.error(new Error("source failed"));`]);
  const strategy = pick(r, ["", "", ", {highWaterMark: 0}"]);
  return [`let n${name} = 0; const items${name} = [${items.join(", ")}];`,
    `const ${name} = new ReadableStream({ start() { log("${name} start"); }, pull(c) { log("${name} pull", n${name}); if (n${name} < items${name}.length) c.enqueue(new Uint8Array(items${name}[n${name}++])); else { ${last} } }, cancel(reason) { log("${name} cancel", show(reason)); } }${strategy});`];
}

function responses(r, index) {
  const lines = [`const describe = (name, p) => log(name, p.status, p.ok, JSON.stringify(p.statusText), p.type, JSON.stringify(p.url), p.redirected, p.bodyUsed, p.body === null, [...p.headers].map(h => h.join("=")).join("&"));`];
  const kind = pick(r, ["none", "text", "text", "bytes", "bytes", "params", "stream", "stream", "stream"]);
  let body = "null";
  if (kind === "text") body = pick(r, TEXTS);
  else if (kind === "bytes") body = pick(r, BYTES);
  else if (kind === "params") body = `new URLSearchParams("a=1&b=%C3%A9")`;
  else if (kind === "stream") { lines.push(...source(r, "src")); body = "src"; }
  const init = [pick(r, ["", "", "status: 201", "status: 404", "status: 500", "status: 204", "status: 199", "status: 600"]),
    pick(r, ["", "", `statusText: "Fine"`]), pick(r, HEADERS) && `headers: ${pick(r, HEADERS.slice(1))}`].filter(Boolean).join(", ");
  const first = kind === "none" && !init && chance(r, 0.5) ? "" : body;
  lines.push(`let p0; try { p0 = new Response(${first}${init && `, {${init}}`}); } catch (e) { log("p0 threw", show(e)); p0 = new Response("spare"); }`,
    `describe("p0", p0);`);
  // Cancelling one branch of a cloned body settles only when the other is
  // cancelled too, so a program that has cloned leaves no loop early.
  let cloned = false;
  const names = ["p0"];
  for (let k = 1, acts = 3 + int(r, 4); k < acts; ++k) {
    const act = pick(r, ["read", "read", "read", "clone", "reader", "loop", "static", "state", "partial"]);
    const p = pick(r, names);
    if (act === "read") lines.push(`await read("${p}", ${p}, "${pick(r, READS)}");`);
    else if (act === "clone") {
      lines.push(`let p${k}; try { p${k} = ${p}.clone(); describe("p${k}", p${k}); } catch (e) { log("clone threw", show(e)); p${k} = new Response(null); }`);
      names.push(`p${k}`);
      cloned = true;
    } else if (act === "reader") {
      lines.push(`if (${p}.body) { try { const reader = ${p}.body.getReader(); log("${p} locked", ${p}.body.locked, ${p}.bodyUsed); for (;;) { const step = await reader.read(); log("${p} chunk", step.done ? "done" : step.value.constructor.name + ":" + hex(step.value)); if (step.done) break; } log("${p} used", ${p}.bodyUsed); } catch (e) { log("${p} reader threw", show(e)); } }`);
    } else if (act === "loop") {
      const stop = cloned ? "" : pick(r, ["", "", " break;"]);
      lines.push(`if (${p}.body) { try { for await (const chunk of ${p}.body) { log("${p} piece", hex(chunk));${stop} } log("${p} loop over", ${p}.bodyUsed, ${p}.body.locked); } catch (e) { log("${p} loop threw", show(e)); } }`);
    } else if (act === "partial") {
      lines.push(`if (${p}.body) { try { const reader = ${p}.body.getReader(); const step = await reader.read(); log("${p} first", step.done ? "done" : hex(step.value)); ${pick(r, [cloned ? `log("${p} kept");` : `await reader.cancel("enough"); log("${p} cancelled");`, `reader.releaseLock(); log("${p} released", ${p}.body.locked, ${p}.bodyUsed);`])} } catch (e) { log("${p} partial threw", show(e)); } }`);
    } else if (act === "static") {
      lines.push(pick(r, [
        `{ const j = Response.json({a: [1, "é"]}, {status: 202, headers: {"x-j": "1"}}); describe("json", j); await read("json", j, "text"); }`,
        `{ const e = Response.error(); describe("error", e); await read("error", e, "text"); }`,
        `{ const d = Response.redirect("https://fixture.invalid/next?a=b c", 302); describe("redirect", d); }`,
        `attempt("redirect status", () => Response.redirect("https://fixture.invalid/next", 200).status);`,
        `attempt("null body status", () => new Response("x", {status: 204}).status);`,
        `attempt("json status", () => Response.json(1, {status: 205}).status);`,
      ]));
    } else lines.push(`log("${p} state", ${p}.bodyUsed, ${p}.body === null ? "none" : ${p}.body.locked);`);
  }
  return program("response", index, lines);
}

const CHUNKS = [["6162", "63", "6465"], ["7b2261223a", "5b312c325d7d"], ["c3", "a9"], ["00ff10"], [], ["efbbbf68", "69"]];

function fetches(r, index) {
  const lines = [`let resp;`], script = [];
  const upload = pick(r, ["none", "none", "none", "text", "bytes", "stream"]);
  const abort = upload === "stream" ? "none" : pick(r, ["none", "none", "none", "before", "head", "chunks", "chunks", "after", "timeout", "any"]);
  const consume = pick(r, ["text", "text", "json", "arrayBuffer", "bytes", "reader", "reader", "loop", "break", "cancel", "none"]);
  const failure = pick(r, ["none", "none", "none", "none", "none", "early", "mid"]);
  const chunks = pick(r, CHUNKS);
  // Gaps: the head, each chunk and the end, in order, each in a drawn gap.
  let gap = int(r, 3);
  const headGap = gap;
  const wants = upload === "stream" ? 1 + int(r, 3) : 0;
  for (let i = 0; i < wants; ++i) script.push({ at: 10 * int(r, headGap + 1) + 1 + i, fetch: 1, want: true });
  if (failure === "early") script.push({ at: 10 * gap + 5, fetch: 1, fail: "connection refused" });
  else {
    script.push({ at: 10 * gap + 3, fetch: 1, head: { status: pick(r, [200, 200, 201, 404, 503]), statusText: pick(r, ["", "OK", "Odd"]),
      headers: pick(r, [[], [["content-type", "text/plain"]], [["x-b", "2"], ["content-type", "application/json"], ["x-a", "1"]]]) } });
    chunks.forEach((chunk, i) => {
      gap += int(r, 3);
      script.push({ at: 10 * gap + 4 + i, fetch: 1, chunk });
      if (failure === "mid" && i === 0) { gap += int(r, 2); script.push({ at: 10 * gap + 8, fetch: 1, fail: "connection reset" }); }
    });
    gap += int(r, 2);
    script.push({ at: 10 * gap + 9, fetch: 1, end: true });
  }
  const endGap = gap;
  const reason = pick(r, REASONS);
  let signal = "";
  if (abort === "before") {
    signal = pick(r, [`AbortSignal.abort(${reason})`, `(c.abort(${reason}), c.signal)`]);
  } else if (abort === "timeout") signal = `AbortSignal.timeout(${10 * int(r, endGap + 2) + pick(r, [2, 8])})`;
  else if (abort === "any") signal = `AbortSignal.any([c.signal, AbortSignal.timeout(${10 * int(r, endGap + 3) + pick(r, [2, 8])})])`;
  else if (abort !== "none" || chance(r, 0.3)) signal = "c.signal";
  if (signal.includes("c.")) lines.push(`const c = new AbortController();`);
  if (signal) lines.push(`const signal = ${signal};`, `signal.addEventListener("abort", () => log("signal fired", show(signal.reason)));`);
  let request = "";
  if (upload === "text") request = `method: "POST", body: ${pick(r, TEXTS)}, headers: {"X-Kind": "text"}`;
  else if (upload === "bytes") request = `method: "PUT", body: ${pick(r, BYTES)}`;
  else if (upload === "stream") { lines.push(...source(r, "up")); request = `method: "POST", body: up, duplex: "half"`; }
  const init = [request, signal && "signal"].filter(Boolean).join(", ");
  lines.push(`const p = fetch(${pick(r, [`"https://fixture.invalid/data?k=${index}"`, `new URL("/x/../y?q=1", "https://fixture.invalid")`])}${init && `, {${init}}`});`,
    `p.then(v => { resp = v; log("resolved", v.status, v.ok, JSON.stringify(v.statusText), v.type, v.url, v.redirected, v.bodyUsed, [...v.headers].map(h => h.join("=")).join("&")); }, e => log("rejected", show(e)${signal ? ", e === signal.reason" : ""}));`,
    `log("called");`);
  const at = { consume: headGap + 1 + int(r, 3) };
  if (abort === "head") at.abort = 1 + int(r, Math.max(1, headGap));
  else if (abort === "chunks") at.abort = headGap + 1 + int(r, Math.max(1, endGap - headGap));
  else if (abort === "after") at.abort = Math.max(endGap, at.consume) + 2;
  else if (abort === "any" && chance(r, 0.5)) at.abort = 1 + int(r, endGap + 2);
  const steps = Math.max(endGap + 3, at.consume + 2, (at.abort ?? 0) + 1);
  const taken = {
    text: `resp.text().then(v => log("text", JSON.stringify(v), resp.bodyUsed), e => log("text rejected", show(e)));`,
    json: `resp.json().then(v => log("json", JSON.stringify(v)), e => log("json rejected", e.constructor.name === "SyntaxError" ? "SyntaxError" : show(e)));`,
    arrayBuffer: `resp.arrayBuffer().then(v => log("buffer", v.constructor.name, hex(v)), e => log("buffer rejected", show(e)));`,
    bytes: `resp.bytes().then(v => log("bytes", v.constructor.name, hex(v)), e => log("bytes rejected", show(e)));`,
    reader: `{ const reader = resp.body.getReader(); const pump = () => reader.read().then(step => { log("chunk", step.done ? "done" : step.value.constructor.name + ":" + hex(step.value)); if (!step.done) return pump(); }, e => log("read rejected", show(e))); pump(); log("locked", resp.body.locked, resp.bodyUsed); }`,
    loop: `(async () => { try { for await (const chunk of resp.body) log("piece", hex(chunk)); log("loop over", resp.bodyUsed); } catch (e) { log("loop threw", show(e)); } })();`,
    break: `(async () => { try { for await (const chunk of resp.body) { log("piece", hex(chunk)); break; } log("loop left", resp.bodyUsed, resp.body.locked); } catch (e) { log("loop threw", show(e)); } })();`,
    cancel: `{ const reader = resp.body.getReader(); reader.read().then(step => { log("first", step.done ? "done" : hex(step.value)); return reader.cancel("enough"); }).then(() => log("cancelled"), e => log("cancel rejected", show(e))); }`,
  };
  for (let step = 1; step <= steps; ++step) {
    lines.push(`await sleep(10); log("step ${step}");`);
    if (step === at.abort && signal.includes("c.")) lines.push(`c.abort(${reason}); log("abort returned", c.signal.aborted);`);
    if (step === at.consume && consume !== "none") lines.push(`if (resp) ${taken[consume]} else log("no response");`);
    if (chance(r, 0.25)) lines.push(`queueMicrotask(() => log("micro ${step}")); setTimeout(() => log("task ${step}"), 0);`);
    if (chance(r, 0.2)) lines.push(`log("state", resp ? resp.bodyUsed : "none"${signal ? ", signal.aborted" : ""});`);
    if (step === at.consume + 1 && chance(r, 0.3)) lines.push(`if (resp) resp.text().then(v => log("again", JSON.stringify(v)), e => log("again rejected", show(e)));`);
  }
  lines.push(`await sleep(10); log("end", resp ? resp.bodyUsed : "none"${signal ? ", signal.aborted" : ""});`);
  script.sort((a, b) => a.at - b.at);
  return program("fetch", index, lines, script);
}

function sockets(r, index) {
  const lines = [], script = [];
  const url = pick(r, ["wss://fixture.invalid/s", "https://fixture.invalid/s?k=1", "ws://fixture.invalid:8080/p"]);
  lines.push(`const ws = new WebSocket("${url}");`,
    `log("made", ws.url, ws.readyState, ws.binaryType, JSON.stringify(ws.protocol), JSON.stringify(ws.extensions), ws.bufferedAmount);`,
    `const data = e => typeof e.data === "string" ? JSON.stringify(e.data) : e.data.constructor.name + ":" + hex(e.data);`);
  const shown = { open: `e.constructor.name, e.type, ws.readyState`, message: `e.constructor.name, data(e), ws.readyState`,
    error: `e.constructor.name, e.type, ws.readyState`, close: `e.constructor.name, e.code, JSON.stringify(e.reason), e.wasClean, ws.readyState` };
  for (const type of ["open", "message", "error", "close"]) {
    const how = pick(r, ["on", "on", "listener", "both", "both"]);
    if (how !== "on") lines.push(`ws.addEventListener("${type}", e => log("${type} listener", ${shown[type]}, e.target === ws));`);
    if (how !== "listener") lines.push(`ws.on${type} = e => log("on${type}", ${shown[type]});`);
    if (how === "both" && chance(r, 0.3)) lines.push(`ws.addEventListener("${type}", () => log("${type} once"), {once: true});`);
  }
  const fate = pick(r, ["client", "client", "server", "server", "refused", "abandon", "open"]);
  const openGap = int(r, 3);
  if (chance(r, 0.4)) lines.push(`attempt("early send", () => ws.send("early"));`);
  if (fate === "abandon") {
    const when = int(r, openGap + 1);
    script.push({ at: 10 * openGap + 5, socket: 1, open: true });
    for (let step = 1; step <= openGap + 2; ++step) {
      lines.push(`await sleep(10); log("step ${step}");`);
      if (step === when + 1 && when < openGap) lines.push(`ws.close(${pick(r, ["", "3000", `3000, "never mind"`])}); log("close returned");`);
    }
    if (when >= openGap) lines.splice(lines.findIndex(line => line.startsWith("await")), 0, `ws.close(); log("close returned");`);
    return program("socket", index, lines, script);
  }
  if (fate === "refused") script.push({ at: 10 * openGap + 5, socket: 1, fail: "connection refused" });
  else script.push({ at: 10 * openGap + 5, socket: 1, open: true });
  let gap = openGap;
  const acts = new Map();
  const add = (step, line) => acts.set(step, [...(acts.get(step) ?? []), line]);
  const binary = chance(r, 0.6);
  if (binary) add(openGap + 1, `ws.binaryType = "arraybuffer"; log("binaryType", ws.binaryType);`);
  for (let i = 0, frames = int(r, 4); i < frames; ++i) {
    gap += 1 + int(r, 2);
    if (binary && chance(r, 0.5)) script.push({ at: 10 * gap + 5, socket: 1, binary: pick(r, ["010203", "", "ff00"]) });
    else script.push({ at: 10 * gap + 5, socket: 1, text: pick(r, ["héllo", "", "{\"n\":1}"]) });
    if (chance(r, 0.6)) add(gap + 1, `attempt("send", () => ws.send(${pick(r, [`"out ${i}"`, `"é"`, `new Uint8Array([1, 2, 3])`, `new Uint8Array([1, 2, 3, 4]).subarray(1, 3)`, `new Uint8Array([5]).buffer`])}));`);
  }
  gap += 1;
  if (fate === "client") {
    const close = pick(r, [[], [1000, ""], [3001, "bye"], [4999, "é"]]);
    add(gap, `attempt("close", () => ws.close(${close.map(item => JSON.stringify(item)).join(", ")})); log("closing", ws.readyState);`);
    if (chance(r, 0.4)) { script.push({ at: 10 * gap + 3, socket: 1, text: "while closing" }); }
    if (chance(r, 0.4)) add(gap + 1, `attempt("send while closing", () => ws.send("late")); attempt("close again", () => ws.close());`);
    gap += 1 + int(r, 2);
    script.push({ at: 10 * gap + 5, socket: 1, close });
  } else if (fate === "server") {
    script.push({ at: 10 * gap + 5, socket: 1, close: pick(r, [[1000, ""], [4000, "srv"], [1001, "going away"]]) });
    if (chance(r, 0.5)) script.push({ at: 10 * gap + 7, socket: 1, text: "after close" });
  }
  if (chance(r, 0.5)) add(gap + 1, pick(r, [
    `attempt("close code", () => ws.close(999));`, `attempt("close code", () => ws.close(1001));`,
    `attempt("close reason", () => ws.close(3000, "x".repeat(124)));`, `attempt("send after", () => ws.send("after")); log("after", ws.readyState);`,
    `attempt("scheme", () => new WebSocket("ftp://fixture.invalid/").url);`, `attempt("fragment", () => new WebSocket("wss://fixture.invalid/#f").url);`,
  ]));
  for (let step = 1; step <= gap + 2; ++step) {
    lines.push(`await sleep(10); log("step ${step}", ws.readyState);`);
    lines.push(...(acts.get(step) ?? []));
  }
  script.sort((a, b) => a.at - b.at);
  return program("socket", index, lines, script);
}

// Five things a data module relies on, each drawn eight ways: a body read
// whole while a reader holds it; a signal aborted in the reaction that
// receives the response; a timeout due at the instant of a host reply,
// with the reply first and, in a `late` program, the timer first; a
// socket listener added with a signal; and a close from inside a handler.
function relied(r, index) {
  const which = ["locked", "reaction", "instant", "listener", "closing"][index % 5];
  const lines = [], script = [];
  const reason = pick(r, REASONS);
  let late = false, steps;
  if (which === "listener" || which === "closing") {
    lines.push(`const ws = new WebSocket("wss://fixture.invalid/s?k=${index}");`, `ws.binaryType = "arraybuffer";`,
      `const data = e => typeof e.data === "string" ? JSON.stringify(e.data) : e.data.constructor.name + ":" + hex(e.data);`);
    const openGap = int(r, 2), frames = 2 + int(r, 3), acts = new Map();
    script.push({ at: 10 * openGap + 5, socket: 1, open: true });
    let gap = openGap;
    for (let i = 0; i < frames; ++i) {
      gap += int(r, 2);
      script.push({ at: 10 * gap + 6 + i, socket: 1, ...(chance(r, 0.25) ? { binary: pick(r, ["0102", ""]) } : { text: `m${i}` }) });
    }
    let close = [1000, "done"];
    if (which === "listener") {
      const mode = pick(r, ["step", "step", "inside", "inside", "already", "once"]);
      lines.push(`const c = new AbortController();`);
      if (mode === "already") lines.push(`c.abort(${reason});`);
      lines.push(`ws.addEventListener("message", e => { log("first", data(e));${mode === "inside" ? ` if (e.data === "m${int(r, frames)}") { c.abort(${reason}); log("aborted inside", c.signal.aborted); }` : ""} });`,
        `ws.addEventListener("message", e => log("signalled", data(e), e.target === ws), {signal: c.signal${mode === "once" ? ", once: true" : ""}});`,
        `ws.addEventListener("open", () => log("open signalled", ws.readyState), {signal: c.signal});`,
        `ws.addEventListener("close", e => log("close", e.code, e.wasClean), {signal: ${pick(r, ["c.signal", "AbortSignal.abort()", "new AbortController().signal"])}});`,
        `ws.onmessage = e => log("onmessage", data(e));`, `ws.onclose = e => log("onclose", e.code, ws.readyState);`);
      if (mode === "step" || mode === "once") acts.set(openGap + 1 + int(r, 3), `c.abort(${reason}); log("aborted", c.signal.aborted);`);
    } else {
      const args = pick(r, [[], [1000, "bye"], [3001, "enough"]]);
      const call = `ws.close(${args.map(item => JSON.stringify(item)).join(", ")}); log("closing", ws.readyState);`;
      const where = pick(r, ["message", "message", "message", "open"]);
      close = args;
      lines.push(`ws.onopen = e => { log("onopen", ws.readyState);${where === "open" ? " " + call : ""} };`,
        `ws.onmessage = e => { log("onmessage", data(e), ws.readyState); if (e.data === "m${int(r, frames)}") { ${call}${chance(r, 0.5) ? ` attempt("send while closing", () => ws.send("late"));` : ""} } };`,
        `ws.onclose = e => log("onclose", e.code, JSON.stringify(e.reason), e.wasClean, ws.readyState);`, `ws.onerror = e => log("onerror", ws.readyState);`);
      if (chance(r, 0.5)) lines.push(`ws.addEventListener("message", e => log("heard", data(e), ws.readyState));`);
    }
    gap += 1 + int(r, 2);
    script.push({ at: 10 * gap + 5, socket: 1, close });
    for (let step = 1; step <= gap + 2; ++step) {
      lines.push(`await sleep(10); log("step ${step}", ws.readyState);`);
      if (acts.has(step)) lines.push(acts.get(step));
    }
    return program("relied", index, lines, script);
  }
  // A fetch whose head, chunks and end each fall in a gap of their own.
  // In an `instant` program one of them falls on a step's own instant.
  const chunks = pick(r, CHUNKS.filter(list => list.length > 0));
  const on = which === "instant" ? pick(r, ["head", "head", "chunk", "end"]) : "";
  let gap = int(r, 2), instant = 0;
  const place = (name, event) => {
    gap += 1;
    if (name === on && instant === 0) { instant = 10 * gap; script.push({ at: instant, fetch: 1, ...event }); }
    else script.push({ at: 10 * gap + 5, fetch: 1, ...event });
  };
  place("head", { head: { status: 200, statusText: "OK", headers: [["content-type", "text/plain"]] } });
  const headGap = gap;
  chunks.forEach((chunk, i) => place(i === 0 ? "chunk" : "", { chunk }));
  place("end", { end: true });
  steps = gap + 2;
  const url = `"https://fixture.invalid/r?k=${index}"`;
  const taken = pick(r, ["text", "text", "json", "arrayBuffer", "bytes"]);
  lines.push(`let resp;`);
  if (which === "locked") {
    lines.push(`fetch(${url}).then(v => { resp = v; log("resolved", v.status); }, e => log("rejected", show(e)));`);
    const after = pick(r, ["release", "release", "drain", "drain", "leave"]);
    const reading = chance(r, 0.5);
    const at = headGap + 1 + int(r, 2);
    for (let step = 1; step <= steps; ++step) {
      lines.push(`await sleep(10); log("step ${step}");`);
      if (step !== at) continue;
      lines.push(`const reader = resp.body.getReader(); log("locked", resp.body.locked, resp.bodyUsed);`);
      // A read made in the job that releases its reader: marked, and compared as an intended difference.
      const label = after === "release" ? "read across a release" : "chunk";
      if (reading) lines.push(`reader.read().then(step => log("${label}", step.done ? "done" : hex(step.value)), e => log("${label}", "rejected", show(e)));`);
      lines.push(`await read("held", resp, "${taken}");`);
      if (after === "release") lines.push(`reader.releaseLock(); log("released", resp.body.locked, resp.bodyUsed);`, `read("freed", resp, "${pick(r, READS)}");`);
      else if (after === "drain") lines.push(`(async () => { try { for (;;) { const step = await reader.read(); log("chunk", step.done ? "done" : hex(step.value)); if (step.done) break; } log("drained", resp.bodyUsed); } catch (e) { log("drain threw", show(e)); } })();`);
    }
    lines.push(`await sleep(10); log("end", resp.bodyUsed);`);
    return program("relied", index, lines, script);
  }
  if (which === "reaction") {
    const how = pick(r, [`r.text()`, `r.text()`, `r.json()`, `r.arrayBuffer()`, `r.bytes()`, `r.body.getReader().read()`, `r.clone().text()`]);
    lines.push(`const c = new AbortController();`, `c.signal.addEventListener("abort", () => log("signal fired", show(c.signal.reason)));`,
      `fetch(${url}, {signal: c.signal}).then(r => { resp = r; c.abort(${reason}); log("aborted in the reaction", c.signal.aborted, r.bodyUsed); return ${how}; }).then(v => log("fulfilled", typeof v), e => log("rejected", show(e), e === c.signal.reason));`);
    for (let step = 1; step <= steps; ++step) {
      lines.push(`await sleep(10); log("step ${step}");`);
      if (step === headGap + 1 && chance(r, 0.5)) lines.push(`read("later", resp, "${taken}");`);
    }
    lines.push(`await sleep(10); log("end", resp ? resp.bodyUsed : "none");`);
    return program("relied", index, lines, script);
  }
  late = chance(r, 0.5);
  const any = chance(r, 0.4);
  lines.push(any ? `const c = new AbortController(); const signal = AbortSignal.any([c.signal, AbortSignal.timeout(${instant})]);` : `const signal = AbortSignal.timeout(${instant});`,
    `signal.addEventListener("abort", () => log("signal fired", show(signal.reason)));`,
    `fetch(${url}, {signal}).then(v => { resp = v; log("resolved", v.status, signal.aborted); }, e => log("rejected", show(e), e === signal.reason));`);
  const consume = pick(r, ["read", "read", "reader", "none"]);
  const at = headGap + int(r, 2);
  for (let step = 1; step <= steps; ++step) {
    lines.push(`await sleep(10); log("step ${step}", signal.aborted);`);
    if (step !== at) continue;
    if (consume === "read") lines.push(`if (resp) read("body", resp, "${taken}"); else log("no response");`);
    else if (consume === "reader") lines.push(`if (resp) { const reader = resp.body.getReader(); const pump = () => reader.read().then(step => { log("chunk", step.done ? "done" : hex(step.value)); if (!step.done) return pump(); }, e => log("read rejected", show(e))); pump(); } else log("no response");`);
  }
  lines.push(`await sleep(10); log("end", resp ? resp.bodyUsed : "none", signal.aborted);`);
  return { ...program("relied", index, lines, script), ...(late ? { late: true } : {}) };
}

// Four more, each drawn six ways: an abort listener that stops its event
// before a fetch or a Request follows the signal; a streamed request body
// whose source fails after the head; a Request refused when made from
// another, which keeps its body; and a listener refused for its signal.
function checked(r, index) {
  const which = ["stopped", "broken", "kept", "refused"][index % 4];
  const lines = [], script = [];
  const reason = pick(r, REASONS);
  if (which === "kept") {
    const body = pick(r, [...TEXTS, ...BYTES]);
    lines.push(`const q = new Request("https://fixture.invalid/k?k=${index}", {method: "POST", body: ${body}});`,
      pick(r, [`attempt("get from a post", () => new Request(q, {method: "GET"}).method);`, `attempt("head from a post", () => new Request(q, {method: "HEAD"}).method);`,
        `attempt("forbidden from a post", () => new Request(q, {method: "TRACE"}).method);`, `attempt("option from a post", () => new Request(q, {mode: "no-cors", method: "a b"}).method);`]),
      `log("kept", q.bodyUsed, q.method);`, `await read("q", q, "${pick(r, READS)}");`,
      `attempt("spent", () => new Request(q).method);`, `log("after", q.bodyUsed);`);
    return program("checked", index, lines, script);
  }
  if (which === "refused") {
    const bad = pick(r, [`{}`, `{aborted: true}`, `{aborted: false}`, `"signal"`, `new EventTarget()`]);
    lines.push(`const t = new EventTarget(); const heard = e => log("heard", e.type);`,
      `try { t.addEventListener("a", heard, {signal: ${bad}}); log("added"); } catch (e) { log("refused", e.constructor.name); }`,
      `log("dispatch a", t.dispatchEvent(new Event("a")));`,
      `try { t.addEventListener("a", heard, {signal: ${pick(r, ["null", "undefined", "new AbortController().signal", "AbortSignal.abort()"])}}); log("added"); } catch (e) { log("refused", e.constructor.name); }`,
      `log("dispatch a", t.dispatchEvent(new Event("a")));`);
    return program("checked", index, lines, script);
  }
  const chunks = pick(r, CHUNKS.filter(list => list.length > 0));
  let gap = 1 + int(r, 2);
  const headGap = gap;
  script.push({ at: 10 * gap + 5, fetch: 1, head: { status: 200, statusText: "OK", headers: [] } });
  chunks.forEach(chunk => { gap += 1; script.push({ at: 10 * gap + 5, fetch: 1, chunk }); });
  gap += 1;
  script.push({ at: 10 * gap + 5, fetch: 1, end: true });
  const url = `"https://fixture.invalid/c?k=${index}"`;
  const taken = pick(r, ["text", "text", "arrayBuffer", "bytes"]);
  lines.push(`let resp;`);
  if (which === "stopped") {
    const when = pick(r, ["head", "head", "body", "body", "request"]);
    lines.push(`const c = new AbortController();`, `c.signal.addEventListener("abort", e => { e.stopImmediatePropagation(); log("stopped the event"); });`,
      `c.signal.addEventListener("abort", () => log("a later listener"));`);
    if (when === "request") lines.push(`const q = new Request(${url}, {signal: c.signal});`,
      `q.signal.addEventListener("abort", () => log("the request's signal fired", show(q.signal.reason)));`);
    lines.push(`fetch(${when === "request" ? "q" : `${url}, {signal: c.signal}`}).then(v => { resp = v; log("resolved", v.status); }, e => log("rejected", show(e), e === c.signal.reason));`);
    const at = when === "body" ? headGap + 1 + int(r, 2) : 1 + int(r, headGap);
    for (let step = 1; step <= gap + 2; ++step) {
      lines.push(`await sleep(10); log("step ${step}");`);
      if (step === headGap + 1) lines.push(`if (resp) read("body", resp, "${taken}"); else log("no response");`);
      if (step === at) lines.push(`c.abort(${reason}); log("abort returned", c.signal.aborted${when === "request" ? ", q.signal.aborted" : ""});`);
    }
  } else {
    // The source of a streamed request body fails, or ends, after the head.
    const first = pick(r, ["", "ctl.enqueue(new Uint8Array([1, 2]));"]);
    lines.push(`let ctl;`, `const up = new ReadableStream({ start(k) { ctl = k; ${first} }, cancel(reason) { log("up cancel", show(reason)); } });`,
      `fetch(${url}, {method: "POST", body: up, duplex: "half"}).then(v => { resp = v; log("resolved", v.status); }, e => log("rejected", show(e)));`);
    // The host takes the chunk the source began with, and asks for no other.
    if (first) script.push({ at: 1, fetch: 1, want: true });
    const order = pick(r, ["read first", "read first", "break first"]);
    const at = headGap + 1 + int(r, 2);
    const act = pick(r, [`ctl.error(new Error("upload broke")); log("broke");`, `ctl.error(new Error("upload broke")); log("broke");`, `ctl.close(); log("closed");`]);
    for (let step = 1; step <= gap + 3; ++step) {
      lines.push(`await sleep(10); log("step ${step}");`);
      if (step !== at) continue;
      const reading = `if (resp) read("body", resp, "${taken}"); else log("no response");`;
      lines.push(...(order === "read first" ? [reading, act] : [act, reading]));
    }
  }
  lines.push(`await sleep(10); log("end", resp ? resp.bodyUsed : "none");`);
  script.sort((a, b) => a.at - b.at);
  const made = program("checked", index, lines, script);
  // The reference follows a signal by an abort listener, which the stop
  // silences. The twin is the same program without the stop: its record
  // is what a fetch that follows the signal's own steps must give.
  return which === "stopped" ? { ...made, twin: made.body.replace("e.stopImmediatePropagation(); ", "") } : made;
}

const FAMILY = [[events, 48, 0x1189], [aborts, 64, 0x2189], [requests, 40, 0x3189], [responses, 64, 0x4189], [fetches, 144, 0x5189], [sockets, 56, 0x6189],
  [relied, 40, 0x9189], [checked, 24, 0xb189]];

export function draw() {
  const programs = [];
  for (const [make, count, seed] of FAMILY) {
    const r = generator(seed);
    for (let i = 0; i < count; ++i) programs.push(make(r, i));
  }
  return programs;
}
