// `@exact/keyboard` made by `exact-static-web`'s module host (`web/src/modules.js`):
// two sessions in one document, each started by calling `$mounted(root)`, dismiss only
// the input focused inside the element their own mount built into (LLP 1172.008 E12, LLP 1241 D3).
import { expect, test } from "bun:test";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const MODULES_FILE = fileURLToPath(new URL("../../../../web/src/modules.js", import.meta.url));

let seeds = 0;

/** `web/src/modules.js` with each edit applied, loaded as a fresh ES module. */
async function hostWith(...edits) {
  let source = readFileSync(MODULES_FILE, "utf8");
  for (const [anchor, replacement] of edits) {
    expect(source.split(anchor).length - 1).toBe(1);
    source = source.replace(anchor, replacement);
  }
  seeds += 1;
  const dir = mkdtempSync(join(tmpdir(), "exact-keyboard-host-seed-"));
  const file = join(dir, `modules-seed-${seeds}.mjs`);
  try {
    writeFileSync(file, source);
    return await import(pathToFileURL(file).href);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function element(name, parent, document) {
  const el = {
    name,
    parent,
    ownerDocument: document,
    blurred: 0,
    contains(other) {
      for (let node = other; node; node = node.parent) if (node === el) return true;
      return false;
    },
    blur() {
      el.blurred += 1;
    },
    dataset: {},
    firstElementChild: null,
    addEventListener() {},
    getElementsByTagName: () => [],
    querySelector: () => null,
    querySelectorAll: () => [],
  };
  return el;
}

/** One page holding two mount elements, each with one input; `#exact-root` stays stably
 * bound to `rootA` across every boot so two sessions can only isolate focus through the
 * owning root passed into `$mounted(root)`. */
function page() {
  const document = { activeElement: null };
  document.querySelector = () => null;
  document.querySelectorAll = () => [];
  document.addEventListener = () => {};
  document.documentElement = element("html", null, document);
  const rootA = element("rootA", document.documentElement, document);
  const rootB = element("rootB", document.documentElement, document);
  document.getElementById = (id) => (id === "exact-root" ? rootA : null);
  const inputA = element("inputA", rootA, document);
  const inputB = element("inputB", rootB, document);
  return { document, rootA, rootB, inputA, inputB };
}

/** A keyboard session started as `exact-static-web` starts one (`const $mounted = modules(...); $mounted(root)`). */
async function hostSession(host, p, root) {
  let made;
  const keyboard = async () => {
    const m = await import("./keyboard.mjs");
    return { implementation: (context) => (made = m.implementation(context)) };
  };
  const rows = { dismiss: ["keyboard.dismiss", true, { gesture: true }, "u"] };
  const before = globalThis.document;
  globalThis.document = p.document;
  try {
    const $mounted = host.modules(rows, { keyboard }, {}, {});
    $mounted(root);
    await $mounted.ready?.();
  } finally {
    globalThis.document = before;
  }
  for (let i = 0; i < 50 && !made; i += 1) await new Promise((done) => setTimeout(done, 1));
  if (!made) throw new Error("the host never made the keyboard implementation");
  return made;
}

/** The check: each host-made session blurs only the input focused inside its own root. */
async function hostSessionsOwnTheirFocus(host) {
  const p = page();
  const a = await hostSession(host, p, p.rootA);
  const b = await hostSession(host, p, p.rootB);
  p.document.activeElement = p.inputA;
  await b.dismiss({});
  const bOnA = p.inputA.blurred;
  await a.dismiss({});
  const aOnA = p.inputA.blurred - bOnA;
  p.document.activeElement = p.inputB;
  await a.dismiss({});
  const aOnB = p.inputB.blurred;
  await b.dismiss({});
  const bOnB = p.inputB.blurred - aOnB;
  a.destroy();
  b.destroy();
  return { bOnA, aOnA, aOnB, bOnB };
}

test("sessions the web host makes dismiss only their own root's focused input", async () => {
  const host = await import(MODULES_FILE);
  expect(await hostSessionsOwnTheirFocus(host)).toEqual({ bOnA: 0, aOnA: 1, aOnB: 0, bOnB: 1 });
});

test("seeded: a host context without the mount element dismisses nothing", async () => {
  const host = await hostWith(["get root() { return mountRoot; },", "get root() { return null; },"]);
  expect(await hostSessionsOwnTheirFocus(host)).toEqual({ bOnA: 0, aOnA: 0, aOnB: 0, bOnB: 0 });
});

test("seeded: a host context rooted at the document element blurs the other session's input", async () => {
  const host = await hostWith([
    "get root() { return mountRoot; },",
    "get root() { return mountRoot.ownerDocument.documentElement; },",
  ]);
  expect(await hostSessionsOwnTheirFocus(host)).toEqual({ bOnA: 1, aOnA: 1, aOnB: 1, bOnB: 1 });
});

test("seeded: a mount that never passes its root leaves every session without a root", async () => {
  const host = await import(MODULES_FILE);
  const unmounted = {
    modules: (...args) => {
      const m = host.modules(...args);
      const noop = () => m(null);
      noop.ready = () => m.ready();
      return noop;
    },
  };
  expect(await hostSessionsOwnTheirFocus(unmounted)).toEqual({ bOnA: 0, aOnA: 0, aOnB: 0, bOnB: 0 });
});
