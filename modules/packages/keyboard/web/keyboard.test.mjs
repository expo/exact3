import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { createKeyboardSession, implementation, PACKAGE_ID } from "./keyboard.mjs";

const SOURCE = readFileSync(new URL("./keyboard.mjs", import.meta.url), "utf8");

let seeds = 0;

/**
 * Imports a copy of the adapter with `anchor` (present exactly once) replaced. The copy is
 * a `data:` module (the adapter imports nothing), so no file is written.
 */
async function seeded(anchor, replacement, ...more) {
  let source = SOURCE;
  for (const [a, b] of [[anchor, replacement], ...more]) {
    expect(source.split(a).length - 1).toBe(1);
    source = source.replace(a, b);
  }
  seeds += 1;
  source = `${source}\n// seed ${seeds}\n`;
  return import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`);
}

function makeViewport(initialHeight) {
  const listeners = new Map();
  return {
    height: initialHeight,
    offsetTop: 0,
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, new Set());
      listeners.get(type).add(fn);
    },
    removeEventListener(type, fn) {
      listeners.get(type)?.delete(fn);
    },
    dispatch(type) {
      for (const fn of listeners.get(type) ?? []) fn();
    },
    listenerCount(type) {
      return listeners.get(type)?.size ?? 0;
    },
  };
}

/**
 * A window whose frame clock behaves as a browser's: `requestAnimationFrame` and
 * `cancelAnimationFrame` throw `TypeError: Illegal invocation` unless called on it.
 */
function makeWindow(innerHeight, vv) {
  const queue = [];
  let next = 0;
  const win = {
    innerHeight,
    visualViewport: vv,
    requests: 0,
    requestAnimationFrame(fn) {
      if (this !== win) throw new TypeError("Illegal invocation");
      win.requests += 1;
      next += 1;
      queue.push({ id: next, fn });
      return next;
    },
    cancelAnimationFrame(id) {
      if (this !== win) throw new TypeError("Illegal invocation");
      const at = queue.findIndex((f) => f.id === id);
      if (at >= 0) queue.splice(at, 1);
    },
    runFrame() {
      for (const { fn } of queue.splice(0)) fn(0);
    },
    pendingFrames() {
      return queue.length;
    },
  };
  return win;
}

function makeElement(name, parent = null) {
  const el = {
    name,
    parent,
    blurred: 0,
    contains(other) {
      for (let at = other; at; at = at.parent) if (at === el) return true;
      return false;
    },
    blur() {
      el.blurred += 1;
    },
  };
  return el;
}

/** One page: a document element holding two session roots, each with one input. */
function makePage() {
  const html = makeElement("html");
  const rootA = makeElement("rootA", html);
  const rootB = makeElement("rootB", html);
  const inputA = makeElement("inputA", rootA);
  const inputB = makeElement("inputB", rootB);
  const document = { documentElement: html, activeElement: null };
  return { html, rootA, rootB, inputA, inputB, document };
}

/** Bursts of `perFrame` resizes for `frames` frames, then empty frames. */
function runLaw(create, perFrame, frames) {
  const vv = makeViewport(800);
  const win = makeWindow(800, vv);
  const session = create({ window: win });
  let emissions = 0;
  session.subscribeMetrics(() => {
    emissions += 1;
  });
  const started = performance.now();
  for (let f = 0; f < frames; f += 1) {
    for (let p = 0; p < perFrame; p += 1) {
      vv.height = 400 + ((f * perFrame + p) % 200);
      vv.dispatch("resize");
    }
    win.runFrame();
  }
  const afterBursts = emissions;
  for (let f = 0; f < frames; f += 1) win.runFrame();
  const ms = performance.now() - started;
  session.destroy();
  return { pushes: perFrame * frames, frames, requests: win.requests, emissions: afterBursts, idle: emissions - afterBursts, ms };
}

/**
 * Cost law of the metrics stream: P viewport changes over F frames cost P constant-time
 * updates of one pending slot, at most one frame request and one emission per frame
 * that had a change, and nothing in frames without one.
 */
function checkLaw(create) {
  const readings = [runLaw(create, 4, 8), runLaw(create, 32, 64)];
  for (const r of readings) {
    console.log(`keyboard metrics law: ${JSON.stringify(r)}`);
    expect(r.requests).toBe(r.frames);
    expect(r.emissions).toBe(r.frames);
    expect(r.idle).toBe(0);
  }
}

function checkFrameClockBound(create) {
  const vv = makeViewport(844);
  const win = makeWindow(844, vv);
  const session = create({ window: win });
  const seen = [];
  session.subscribeMetrics((m) => seen.push(m));
  vv.height = 532;
  vv.dispatch("resize");
  expect(win.pendingFrames()).toBe(1);
  win.runFrame();
  expect(seen).toEqual([{ visible: true, heightPx: 312, durationMs: 0 }]);
  vv.height = 600;
  vv.dispatch("resize");
  session.destroy();
  expect(win.pendingFrames()).toBe(0);
}

async function checkSessionsOwnTheirFocus(create) {
  const page = makePage();
  const env = (root) => ({
    window: makeWindow(800, makeViewport(800)),
    document: page.document,
    root,
  });
  const a = create(env(page.rootA));
  const b = create(env(page.rootB));
  page.document.activeElement = page.inputB;
  await a.dismiss({ foreground: true });
  expect(page.inputB.blurred).toBe(0);
  await b.dismiss({ foreground: true });
  expect(page.inputB.blurred).toBe(1);
  page.document.activeElement = page.inputA;
  await b.dismiss({ foreground: true });
  expect(page.inputA.blurred).toBe(0);
  await a.dismiss({ foreground: true });
  expect(page.inputA.blurred).toBe(1);
  a.destroy();
  b.destroy();
}

describe("@exact/keyboard web adapter", () => {
  test("coalesces viewport metrics per frame, dismisses its own focus, and cleans up on destroy", async () => {
    const vv = makeViewport(844);
    const win = makeWindow(844, vv);
    const page = makePage();
    page.document.activeElement = page.inputA;
    const session = createKeyboardSession({ window: win, document: page.document, root: page.rootA });
    const seen = [];
    session.subscribeMetrics((m) => seen.push(m));
    session.setAccessoryItems(["bold", "done"]);
    expect(session.getAccessoryItems()).toEqual(["bold", "done"]);

    vv.height = 700;
    vv.dispatch("resize");
    vv.height = 532;
    vv.dispatch("resize");
    expect(seen.length).toBe(0);
    win.runFrame();
    expect(seen).toEqual([{ visible: true, heightPx: 312, durationMs: 0 }]);

    await session.dismiss({ foreground: true });
    expect(page.inputA.blurred).toBe(1);
    win.runFrame();
    expect(session.getMetrics()).toEqual({ visible: false, heightPx: 0, durationMs: 0 });

    expect(vv.listenerCount("resize")).toBe(1);
    expect(vv.listenerCount("scroll")).toBe(1);
    session.destroy();
    expect(session.isDestroyed()).toBe(true);
    expect(vv.listenerCount("resize")).toBe(0);
    expect(vv.listenerCount("scroll")).toBe(0);
    await expect(session.dismiss({ foreground: true })).rejects.toMatchObject({
      code: "SESSION_DESTROYED",
    });
  });

  test("calls the frame clock as a method of the window that owns it", () => {
    checkFrameClockBound(createKeyboardSession);
  });

  test("seeded: a detached requestAnimationFrame throws Illegal invocation", async () => {
    const m = await seeded(
      "rafHost.requestAnimationFrame(flushFrame)",
      "(0, rafHost.requestAnimationFrame)(flushFrame)",
    );
    expect(() => checkFrameClockBound(m.createKeyboardSession)).toThrow("Illegal invocation");
  });

  test("two sessions in one page never blur each other's focused input", async () => {
    await checkSessionsOwnTheirFocus(createKeyboardSession);
  });

  test("seeded: a dismiss that ignores its root blurs the other session's input", async () => {
    const m = await seeded("if (!owned || ", "if (");
    await expect(checkSessionsOwnTheirFocus(m.createKeyboardSession)).rejects.toThrow("toBe");
  });

  /** Sessions made through `implementation(context, host)`, rooted by `root` or `container`. */
  const throughImplementation = (mod) => {
    let made = 0;
    return (env) => {
      made += 1;
      const rooted = made % 2 === 1 ? { root: env.root } : { container: env.root };
      return mod.implementation(
        { foreground: () => true, ...rooted },
        Object.assign(env.window, { document: env.document }),
      );
    };
  };

  test("implementation(context) roots each session at context.root or context.container", async () => {
    await checkSessionsOwnTheirFocus(throughImplementation({ implementation }));
  });

  test("seeded: an implementation that falls back to the document element is refused", async () => {
    const m = await seeded(
      "const root = env?.root ?? null;",
      "const root = env?.root ?? env?.document?.documentElement ?? null;",
      ["const root = context?.root ?? context?.container ?? null;", "const root = null;"],
    );
    await expect(checkSessionsOwnTheirFocus(throughImplementation(m))).rejects.toThrow("toBe");
  });

  test("without a root, dismiss blurs nothing", async () => {
    const page = makePage();
    page.document.activeElement = page.inputA;
    const session = createKeyboardSession({ window: makeWindow(800, makeViewport(800)), document: page.document });
    await session.dismiss({ foreground: true });
    expect(page.inputA.blurred).toBe(0);
    session.destroy();
  });

  test("refuses dismiss unless the call context says the page is in the foreground", async () => {
    const session = createKeyboardSession({ window: makeWindow(800, makeViewport(800)) });
    await expect(session.dismiss()).rejects.toMatchObject({ code: "FOREGROUND_REQUIRED" });
    await expect(session.dismiss({ foreground: false })).rejects.toMatchObject({
      code: "FOREGROUND_REQUIRED",
    });
    session.destroy();
  });

  test("implementation(context) answers the host's foreground", async () => {
    let shown = false;
    const impl = implementation({ foreground: () => shown });
    expect(impl.packageId).toBe(PACKAGE_ID);
    await expect(impl.dismiss({})).rejects.toMatchObject({ code: "FOREGROUND_REQUIRED" });
    shown = true;
    await expect(impl.dismiss({})).resolves.toBeUndefined();
    impl.destroy();
  });

  test("metrics cost law holds at two sizes eight times apart", () => {
    checkLaw(createKeyboardSession);
  });

  test("seeded: an uncoalesced metrics stream breaks the cost law", async () => {
    const m = await seeded("if (frameHandle !== null) return;", "");
    expect(() => checkLaw(m.createKeyboardSession)).toThrow("toBe");
  });

  test("seeded: post-destroy viewport resize never reaches cleared listeners", () => {
    const vv = makeViewport(800);
    const session = createKeyboardSession({ window: makeWindow(800, vv) });
    let count = 0;
    session.subscribeMetrics(() => {
      count += 1;
    });
    session.destroy();
    vv.height = 480;
    vv.dispatch("resize");
    expect(count).toBe(0);
  });

  test("isolates two sessions' viewports and ignores pinch zoom", () => {
    const vvA = makeViewport(800);
    const vvB = { ...makeViewport(450), scale: 2 };
    const sA = createKeyboardSession({ window: { innerHeight: 800, visualViewport: vvA } });
    const sB = createKeyboardSession({ window: { innerHeight: 900, visualViewport: vvB } });
    vvA.height = 500;
    vvA.dispatch("resize");
    expect(sA.getMetrics().heightPx).toBe(300);
    expect(sB.getMetrics().heightPx).toBe(0);
    sA.destroy();
    vvB.height = 300;
    vvB.offsetTop = 250;
    vvB.dispatch("resize");
    expect(sB.getMetrics().heightPx).toBe(300);
    vvB.offsetTop = 0;
    vvB.scale = 1;
    vvB.height = 600;
    vvB.dispatch("resize");
    expect(sB.getMetrics().heightPx).toBe(300);
    sB.destroy();
  });
});
