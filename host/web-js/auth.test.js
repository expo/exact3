import { test, expect, mock } from "bun:test";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const clock = { now: 0, agent: true };
const journal = [];
let ticket = 0;
let currentOrigin = "app";
// What a page-wide handler would end: the last session's calls. auth.js must never reach it.
const shared = [];
const Origin = { now: () => currentOrigin, personRequired: id => shared.push(id) };
const Invocation = { id: 0 };
const data = {};
mock.module("./rt.js", () => ({ clock, journal, nextTicket: () => ++ticket, Origin, Invocation, data }));
const { install, holds, answer } = await import("./auth.js");

test("authorization URL userinfo is refused without disclosure", async () => {
  globalThis.location = { origin: "https://app.example" };
  clock.agent = true;
  const grants = "auth.session https://*.example.com\nauth.callback https://app.example/.exact/auth/callback";
  install(grants, () => "login");
  const before = journal.length;
  const url = "https://user:review-secret@login.example.com/authorize?code=hidden";
  const pending = openAuthSession(url, { callback: authCallback(), state: "s" });
  for (const hold of holds()) answer({ ticket: hold.ticket, op: "tap", choice: "cancel" });
  const error = await pending.catch(e => e);
  expect(error).toBeInstanceOf(Error);
  expect(error.message).toContain("userinfo");
  expect(error.message).not.toContain("review-secret");
  expect(JSON.stringify(holds())).not.toContain("review-secret");
  expect(journal.slice(before).join("\n")).not.toContain("review-secret");
});

test("callback userinfo is refused without disclosure", async () => {
  globalThis.location = { origin: "https://app.example" };
  clock.agent = true;
  install("auth.session https://login.example.com", () => "login");
  const pending = openAuthSession("https://login.example.com/authorize", { callback: "https://user:review-secret@app.example/cb", state: "s" });
  for (const hold of holds()) answer({ ticket: hold.ticket, op: "tap", choice: "cancel" });
  const error = await pending.catch(e => e);
  expect(error.message).toContain("userinfo");
  expect(error.message).not.toContain("review-secret");
});

test("single-slash https callback cannot disclose userinfo", async () => {
  globalThis.location = { origin: "https://app.example" };
  clock.agent = true;
  install("auth.session https://login.example.com", () => "login");
  const pending = openAuthSession("https://login.example.com/authorize", { callback: "https:/user:review-secret@app.example/cb", state: "s" });
  for (const hold of holds()) answer({ ticket: hold.ticket, op: "tap", choice: "cancel" });
  const error = await pending.catch(e => e);
  expect(error.status).toBe(502);
  expect(error.message).not.toContain("review-secret");
});

test("backslashed or tabbed https callbacks cannot disclose userinfo", async () => {
  for (const callback of ["https:\\/user:review-secret@app.example/cb", "https://\\/user:review-secret@app.example/cb", "https://app.example/c\tb@user:review-secret"]) {
    globalThis.location = { origin: "https://app.example" };
    clock.agent = true;
    install("auth.session https://login.example.com", () => "login");
    const pending = openAuthSession("https://login.example.com/authorize", { callback, state: "s" });
    for (const hold of holds()) answer({ ticket: hold.ticket, op: "tap", choice: "cancel" });
    const error = await pending.catch(e => e);
    expect(error.status).toBe(502);
    expect(error.message).not.toContain("review-secret");
  }
});

test("ordinary exact-origin sessions still reach a held callback", async () => {
  globalThis.location = { origin: "https://app.example" };
  clock.agent = true;
  install("auth.session https://login.example.com\nauth.callback https://app.example/.exact/auth/callback", () => "login");
  const pending = openAuthSession("https://login.example.com/authorize?code=hidden", { callback: authCallback(), state: "s" });
  const [hold] = holds();
  expect(hold.device.args.origin).toBe("https://login.example.com");
  const callback = "https://app.example/.exact/auth/callback?state=s&code=returned";
  answer({ ticket: hold.ticket, op: "type", text: callback });
  expect(await pending).toBe(callback);
});

test("a loopback callback answers as the runner's arm does on the web (LLP 1133.005 D9)", async () => {
  globalThis.location = { origin: "http://localhost:8080" };
  clock.agent = true;
  install("auth.session https://login.example.com\nauth.callback http://127.0.0.1/oauth/loopback", () => "login");
  const failed = (callback) => openAuthSession("https://login.example.com/authorize", { callback, state: "s" }).catch(e => e);
  // Granted at any port, then 501: a page cannot listen; the scheme in any case, as the runner reads it.
  for (const callback of ["http://127.0.0.1:4332/oauth/loopback", "HTTP://127.0.0.1:4332/oauth/loopback"]) {
    const loopback = await failed(callback);
    expect([loopback.status, loopback.message]).toEqual([501, "a page cannot listen"]);
  }
  // Not granted, or not D9's form (a port `Host` would not carry as written): the grants refuse it first.
  for (const callback of ["http://127.0.0.1:4332/other", "http://127.0.0.1:80/oauth/loopback", "http://127.0.0.1:04332/oauth/loopback", "http://localhost:4332/oauth/loopback"])
    expect((await failed(callback)).status).toBe(403);
  // The page's own callback on a loopback development origin is held as ever.
  const page = openAuthSession("https://login.example.com/authorize", { callback: authCallback(), state: "s" });
  expect(holds().length).toBe(1);
  for (const hold of holds()) answer({ ticket: hold.ticket, op: "tap", choice: "cancel" });
  expect((await page.catch(e => e)).status).toBe(499);
});

test("a state outside the BMP is matched whole, as auth.rs decodes it", async () => {
  globalThis.location = { origin: "https://app.example" };
  clock.agent = true;
  install("auth.session https://login.example.com\nauth.callback https://app.example/cb", () => "login");
  const pending = openAuthSession("https://login.example.com/authorize", { callback: "https://app.example/cb", state: "s😀" });
  const [hold] = holds();
  answer({ ticket: hold.ticket, op: "type", text: "https://app.example/cb?code=c&state=s😀" });
  expect(await pending).toBe("https://app.example/cb?code=c&state=s😀");
});

test('auth grants trim Rust whitespace and keep FEFF as part of a declaration', async () => {
  globalThis.location = { origin: 'https://app.example' };
  clock.agent = true;
  install('\u0085auth.session https://login.example\u0085\nauth.callback https://app.example/cb', () => 'login');
  const pending = openAuthSession('https://login.example/authorize', { callback: 'https://app.example/cb', state: 's' });
  expect(holds()).toHaveLength(1);
  answer({ ticket: holds()[0].ticket, op: 'tap', choice: 'cancel' });
  await expect(pending).rejects.toMatchObject({ status: 499 });
  install('\ufeffauth.session https://login.example\nauth.callback https://app.example/cb', () => 'login');
  await expect(openAuthSession('https://login.example/authorize', { callback: 'https://app.example/cb', state: 's' })).rejects.toMatchObject({ status: 403 });
});

// Only a person's commit opens a sign-in (the `app` origin): a device, wake, tool or background action's, or one this
// module does not know, is refused 403 before its request is read or anything is held or opened, and a tool call asking
// it ends person-required, also when an answer resumed after an `await` (where `Origin.now()` is the app's again) runs
// in a tool's call, whose invocation is ended before the commit's. The call ended is the asking session's own, never
// another's. A drive's declared fixture is a loopback origin, http or https, as the runner's `declared_fixture` reads
// it: its sign-in URL is shown whole, and no other's. `authProblems(auth)` names each of these an auth.js gets wrong.
async function authProblems({ install, holds, answer }) {
  const problems = [];
  const grants = "auth.session https://login.example.com\nauth.session https://127.0.0.1:4400\nauth.session https://[::1]:4400\nauth.session https://fixture.example\nauth.callback https://app.example/.exact/auth/callback";
  // A refusal settles within microtasks; a held request does not settle until it is answered.
  const unsettled = () => new Promise(r => setTimeout(() => r("held"), 0));
  const cancelAll = () => { for (const hold of holds()) answer({ ticket: hold.ticket, op: "tap", choice: "cancel" }); };
  // Each session's tool calls (calls.js `tools`), and the calls each was asked to end.
  const ended = { a: [], b: [] };
  const session = which => ({ personRequired: id => ended[which].push(id) });
  const reset = () => { ended.a.length = 0; ended.b.length = 0; shared.length = 0; };
  let active = null;
  clock.agent = true;
  try {
    globalThis.location = { origin: "https://app.example", search: "" };
    install(grants, () => "login", () => active, session("a"));
    const open = url => openAuthSession(url, { callback: authCallback(), state: "s" }).catch(e => e);
    for (const origin of ["device", "wake", "tool", "action", "a module's"]) {
      currentOrigin = origin;
      Invocation.id = origin === "tool" ? 7 : 0;
      reset();
      const err = await Promise.race([open("https://login.example.com/authorize"), unsettled()]);
      if (err?.status !== 403 || holds().length) problems.push(`${origin}: not refused 403`);
      if (JSON.stringify(ended.a) !== JSON.stringify(origin === "tool" ? [7] : [])) problems.push(`${origin}: person-required ${JSON.stringify(ended.a)}`);
      cancelAll();
    }
    // A request with no callback or state, from a tool: the origin is refused first.
    currentOrigin = "tool";
    Invocation.id = 7;
    reset();
    const malformed = await Promise.race([openAuthSession("https://login.example.com/authorize", {}).catch(e => e), unsettled()]);
    if (malformed?.status !== 403 || JSON.stringify(ended.a) !== "[7]") problems.push("a tool's malformed request: not refused person-required");
    currentOrigin = "app";
    Invocation.id = 0;
    for (const [what, call, id, want] of [
      ["a tool's call resumed after an await", { origin: "tool", invocation: 11 }, 0, [11]],
      ["a tool's call resumed inside another call", { origin: "tool", invocation: 11 }, 7, [11]],
      ["a call of an origin not known", { origin: "elsewhere", invocation: 0 }, 0, []],
    ]) {
      active = call;
      Invocation.id = id;
      reset();
      const err = await Promise.race([open("https://login.example.com/authorize"), unsettled()]);
      if (err?.status !== 403 || holds().length || JSON.stringify(ended.a) !== JSON.stringify(want)) problems.push(`${what}: not refused person-required`);
      cancelAll();
    }
    // Package entry `exact.authSession.open` must refuse 403 + personRequired before reading or destructuring its arg.
    currentOrigin = "tool";
    Invocation.id = 19;
    reset();
    let getterRead = false;
    const poisoned = { get url() { getterRead = true; throw new Error("read before origin check"); } };
    for (const [label, call] of [["missing arg", () => globalThis.exact.authSession.open()], ["poisoned getter", () => globalThis.exact.authSession.open(poisoned)]]) {
      reset();
      getterRead = false;
      let err;
      try { err = await Promise.race([call().catch(e => e), unsettled()]); } catch (e) { err = e; }
      if (err?.status !== 403 || getterRead || JSON.stringify(ended.a) !== "[19]") problems.push(`package entry (${label}): not refused 403 before reading`);
    }
    // Generated session wiring: install without an explicit calls argument falls back to this session's `data.calls`.
    reset();
    currentOrigin = "app";
    active = { origin: "tool", invocation: 27 };
    Invocation.id = 0;
    const fromData = [];
    data.calls = { personRequired: id => fromData.push(id) };
    install(grants, () => "login", () => active);
    const viaData = await Promise.race([globalThis.openAuthSession("https://login.example.com/authorize", {}).catch(e => e), unsettled()]);
    if (viaData?.status !== 403 || JSON.stringify(fromData) !== "[27]" || shared.length) problems.push(`data.calls fallback: ${JSON.stringify({ status: viaData?.status, fromData, shared })}`);
    delete data.calls;
    active = null;
    Invocation.id = 0;
    install(grants, () => "login", () => active, session("a"));
    // Two sessions: A's refusal ends A's call alone, and B, installed after, ends its own.
    const openA = globalThis.openAuthSession;
    install(grants, () => "login", () => null, session("b"));
    const openB = globalThis.openAuthSession;
    currentOrigin = "tool";
    Invocation.id = 21;
    reset();
    await Promise.race([openA("https://login.example.com/authorize", {}).catch(e => e), unsettled()]);
    if (JSON.stringify(ended) !== '{"a":[21],"b":[]}' || shared.length) problems.push(`session A's refusal ended ${JSON.stringify({ ...ended, shared })}`);
    reset();
    await Promise.race([openB("https://login.example.com/authorize", {}).catch(e => e), unsettled()]);
    if (JSON.stringify(ended) !== '{"a":[],"b":[21]}' || shared.length) problems.push(`session B's refusal ended ${JSON.stringify({ ...ended, shared })}`);
    currentOrigin = "app";
    Invocation.id = 0;
    install(grants, () => "login", () => active, session("a"));
    // A person's own commit is held under the agent, as ever.
    const own = open("https://login.example.com/authorize");
    if (holds().length !== 1) problems.push("app: not held");
    cancelAll();
    await own;
    for (const [fixture, url, shown] of [
      ["http://127.0.0.1:4400", "http://127.0.0.1:4400/authorize?client_id=c", false],
      ["https://127.0.0.1:4400", "https://127.0.0.1:4400/authorize?client_id=c", true],
      ["https://[::1]:4400", "https://[::1]:4400/authorize?client_id=c", true],
      ["https://fixture.example", "https://fixture.example/authorize?client_id=c", false],
    ]) {
      globalThis.location = { origin: "https://app.example", search: `?authFixture=${encodeURIComponent(fixture)}` };
      const pending = open(url);
      const [hold] = holds();
      if ((hold?.device.args.url === url) !== shown) problems.push(`fixture ${fixture}: url ${shown ? "not shown" : "shown"}`);
      cancelAll();
      await pending;
    }
  } finally {
    currentOrigin = "app";
    Invocation.id = 0;
    globalThis.location = { origin: "https://app.example" };
  }
  return problems;
}

test("non-app origins are refused 403 and end their own session's tool call person-required; an https loopback fixture is shown", async () => {
  expect(await authProblems({ install, holds, answer })).toEqual([]);
});

/** auth.js with `seed` applied (each [pattern, replacement] must match exactly once), loaded beside this test's rt.js. */
async function seededAuth(seeds) {
  let source = await Bun.file(new URL("./auth.js", import.meta.url)).text();
  for (const [pattern, replacement] of seeds) {
    expect(source.split(pattern).length - 1).toBe(1);
    source = source.replace(pattern, replacement);
  }
  const dir = mkdtempSync(join(tmpdir(), "exact-auth-seed-"));
  try {
    globalThis.__exactAuthTestRt = { clock, journal, nextTicket: () => ++ticket, Origin, Invocation, data };
    writeFileSync(join(dir, "rt.js"), "export const { clock, journal, nextTicket, Origin, Invocation, data } = globalThis.__exactAuthTestRt;\n");
    writeFileSync(join(dir, "admission.js"), `export { trimGrant, grantWords } from ${JSON.stringify(new URL("./admission.js", import.meta.url).pathname)};\n`);
    writeFileSync(join(dir, "auth.js"), source);
    return await import(join(dir, "auth.js"));
  } finally { rmSync(dir, { recursive: true, force: true }); }
}

// Seeds the check above refuses, each auth.js as it was: no origin check; the fixture read as http only; an unknown
// origin folded as a person's; the request read before its origin; the commit's invocation ended before the call's own;
// and the call ended through the page-wide `Origin`, which holds the last session's handler.
test("seeded: an auth.js that admits any origin, or reads an http fixture only, is refused", async () => {
  const anyOrigin = await authProblems(await seededAuth([["if (from !== \"app\") {", "if (false) {"]]));
  expect(anyOrigin).toEqual(["device: not refused 403", "wake: not refused 403", "tool: not refused 403", "tool: person-required []", "action: not refused 403",
    "a module's: not refused 403", "a tool's malformed request: not refused person-required", "a tool's call resumed after an await: not refused person-required",
    "a tool's call resumed inside another call: not refused person-required", "a call of an origin not known: not refused person-required",
    "package entry (missing arg): not refused 403 before reading", "package entry (poisoned getter): not refused 403 before reading",
    'data.calls fallback: {"fromData":[],"shared":[]}',
    'session A\'s refusal ended {"a":[],"b":[],"shared":[]}', 'session B\'s refusal ended {"a":[],"b":[],"shared":[]}']);
  const httpOnly = await authProblems(await seededAuth([["/^https?:\\/\\/(127", "/^http:\\/\\/(127"]]));
  expect(httpOnly).toEqual(["fixture https://127.0.0.1:4400: url not shown", "fixture https://[::1]:4400: url not shown"]);
});

test("seeded: an auth.js that folds an unknown origin as a person's, reads the request first, ends the commit's call first, or ends it page-wide is refused", async () => {
  const failOpen = await authProblems(await seededAuth([["RANK.indexOf(a) < 0 ? a : RANK.indexOf(b) < 0 ||", "RANK.indexOf(b) >= 0 && (RANK.indexOf(a) < 0 ||"], ["RANK.indexOf(b) < RANK.indexOf(a) ? b : a);", "RANK.indexOf(b) < RANK.indexOf(a)) ? b : a);"]]));
  expect(failOpen).toEqual(["a module's: not refused 403", "a call of an origin not known: not refused person-required"]);
  const readFirst = await authProblems(await seededAuth([["    const active = callOf?.();", "    if (!o || typeof o.callback !== \"string\") return reject(new TypeError(\"no callback\"));\n    const active = callOf?.();"]]));
  expect(readFirst).toEqual(["a tool's malformed request: not refused person-required", "package entry (missing arg): not refused 403 before reading", "package entry (poisoned getter): not refused 403 before reading", 'data.calls fallback: {"fromData":[],"shared":[]}', 'session A\'s refusal ended {"a":[],"b":[],"shared":[]}', 'session B\'s refusal ended {"a":[],"b":[],"shared":[]}']);
  const commitFirst = await authProblems(await seededAuth([["active?.invocation || Invocation?.id", "Invocation?.id || active?.invocation"]]));
  expect(commitFirst).toEqual(["a tool's call resumed inside another call: not refused person-required"]);
  const pageWide = await authProblems(await seededAuth([["(calls ?? data?.calls)?.personRequired?.(id)", "Origin?.personRequired?.(id)"]]));
  expect(pageWide).toEqual(["tool: person-required []", "a tool's malformed request: not refused person-required", "a tool's call resumed after an await: not refused person-required",
    "a tool's call resumed inside another call: not refused person-required", "package entry (missing arg): not refused 403 before reading", "package entry (poisoned getter): not refused 403 before reading",
    'data.calls fallback: {"status":403,"fromData":[],"shared":[27]}',
    'session A\'s refusal ended {"a":[],"b":[],"shared":[21]}', 'session B\'s refusal ended {"a":[],"b":[],"shared":[21]}']);
});
