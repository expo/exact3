// A page's checkpoint holds no answer that can be one account's (LLP 1172.026.006 §8): `answers` leaves out a resource
// emit.rs marks `account`, a list's elements with it, and the page's kept answers of such a resource leave the kept map
// before any resource is made, so neither `keptAnswer` nor a list element's lookup seeds one. Run alone,
// `bun test ./host/web-js/account-checkpoint.test.mjs`: other files mock rt.js for their process.
import { test, expect, mock } from "bun:test";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { createDocument } from "./dom.js";
import { webCompiler } from "./module.mjs";

mock.module("./navigation.js", () => import("../web/navigation.js"));
mock.module("./names.js", () => ({ sourceTypes: {} }));
const SUBJECT = "subject-of-account-a", FRESH = "answer-for-account-b";
const ROOT = resolve(import.meta.dir, "../..");
// A list over a credentialed profile (account-scoped through its arguments) and the compiled page's checkpoint of a
// launch before it: the profile not yet answered (its `else` row), and the list's element for those arguments.
const LIST = `shape Profile
  subject: string
source whoAmI() as shape Profile
  url "https://example.test/me"
  header "Authorization" "Bearer test"
component App
  state ids = ["one"]
  resource profile = whoAmI() as shape Profile else empty(subject="")
  resource details = detailFor(profile.subject, x) for x in ids as shape string
  view
    text profile.subject + details.join(",")
`;
const page = {
  time: 0,
  answers: [
    ["profile", "whoAmI", [], { r: [SUBJECT] }],
    ["notes", "notesFor", [SUBJECT], { r: [SUBJECT] }],
    ["publicNote", "publicNotes", [], { r: ["everyone"] }],
    ["details", "detailFor", ["", "one"], SUBJECT],
  ],
};
// A development reload's carried answers (checkpoint.js `devResource`), runtime values: account A's profile, at the
// arguments the next boot asks with, and a public feed the page's checkpoint does not hold.
const declared = { subject: "s" };
const reload = {
  answers: [
    ["profile", "whoAmI", [], [SUBJECT], declared],
    ["feed", "publicFeed", [], ["everyone"], declared],
  ],
};
const document = createDocument(), select = document.querySelector;
document.querySelector = selector =>
  selector.includes("vnd.exact.checkpoint") ? { textContent: JSON.stringify(page), dataset: {} }
  : selector.includes("vnd.exact.dev-checkpoint") ? { textContent: JSON.stringify(reload) }
  : select(selector);
globalThis.document = document;
globalThis.location ??= { pathname: "/", search: "", href: "http://checkpoint.invalid/", origin: "" };
const { checkpoint, data, keptAnswer } = await import("./rt.js");
const { answers, devResource } = await import("./checkpoint.js");

const record = { subject: "s" };
const answered = (name, source, value, extra = {}) => ({ r: { name, source, settled: [], value: [value], ...extra } });

test("a resource marked account, a list's elements with it, is left out of the page's checkpoint", () => {
  const member = { name: "notes", source: "notesFor", settled: [], value: [SUBJECT] };
  const list = { r: { name: "notes", source: "notesFor", each: true, members: () => [member], account: true } };
  const resources = [answered("profile", "whoAmI", SUBJECT, { account: true }), list, answered("publicNote", "publicNotes", "everyone")];
  const out = answers(resources, [record, ["[]", record], record], {});
  expect(out.answers).toBe('[["publicNote","publicNotes",[],{"r":["everyone"]}]]');
  // Unmarked, the same resources are all written: the mark is what leaves them out.
  for (const { r } of resources) delete r.account;
  expect(answers(resources, [record, ["[]", record], record], {}).answers).toContain(SUBJECT);
});

test("an account resource's kept answers leave before it is made, and the public one's stay", () => {
  expect(keptAnswer("profile", "whoAmI")).toBeDefined();
  // What emit.rs writes before the plan's resources, for each one marked account.
  for (const name of ["profile", "notes"]) checkpoint().kept?.delete(name);
  expect(keptAnswer("profile", "whoAmI")).toBeUndefined();
  expect(checkpoint().kept.get("notes")).toBeUndefined();
  expect(keptAnswer("publicNote", "publicNotes")?.[1]).toEqual(["everyone"]);
});

test("the compiled page's account list adopts no element's page answer and writes none to its checkpoint", async () => {
  // exact-web-js's page for `resource details = detailFor(profile.subject, x) for x in ids`, whose `profile` is
  // credentialed, booted over this page's checkpoint, which holds a stale `details` element for the arguments the
  // boot asks with.
  const { cmd, pre, env } = webCompiler();
  if (cmd === "cargo") throw new Error("build the compiler first: cargo build -p exact-web-js");
  const dir = mkdtempSync(resolve(tmpdir(), "exact-account-list-"));
  try {
    writeFileSync(resolve(dir, "app.contract"), LIST);
    const out = resolve(dir, "out");
    const built = spawnSync(cmd, [...pre, "js", resolve(dir, "app.contract"), "-o", out], { cwd: ROOT, env, encoding: "utf8" });
    expect({ status: built.status, error: built.status ? built.stderr : "" }).toEqual({ status: 0, error: "" });
    // The page's runtime imports are this directory's modules, the very ones this file imported (Bun keys a module by
    // its real path).
    for (const name of readdirSync(import.meta.dir)) {
      if (name.endsWith(".js") && !existsSync(resolve(out, name))) symlinkSync(resolve(import.meta.dir, name), resolve(out, name));
    }
    expect(checkpoint().kept.get("details")).toBeDefined();
    // The credentialed fetch never leaves; the list's source answers when this test says.
    const fetched = globalThis.fetch;
    globalThis.fetch = () => new Promise(() => {});
    const asked = [];
    data.answer = (source, args) => source === "detailFor" ? new Promise(answer => asked.push([args, answer])) : null;
    let state;
    try {
      const { default: app } = await import(pathToFileURL(resolve(out, "app.js")).href);
      const { types, sourceTypes } = await import(pathToFileURL(resolve(out, "names.js")).href);
      state = app();
      const details = state[2].find(({ r }) => r.name === "details").r;
      const capture = () => answers(state[2], types[2], sourceTypes).answers;
      // Showing its type's zero, not the stale answer, and asked with the stale element's arguments.
      expect(details.members().map(element => [element.settled, element.value])).toEqual([[undefined, ""]]);
      expect(asked.map(([args]) => args)).toEqual([["", "one"]]);
      expect(capture()).toBe("[]");
      // Answered for the account signed in now: shown, and still not written.
      asked[0][1](FRESH);
      await Bun.sleep(0);
      expect(details.members().map(element => [element.settled, element.value])).toEqual([[["", "one"], FRESH]]);
      expect(capture()).toBe("[]");
    } finally {
      globalThis.fetch = fetched;
      data.answer = () => null;
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}, 300_000);

test("a development reload carries no account answer at unchanged arguments, and carries the public one", () => {
  // emit.rs's development statements: `$devRes(name, source, args, initial, initialArgs, type, placeholder, declared)`,
  // and for a resource marked account `…, declared, 0, 1)`. Account B signed in since the reload's capture.
  const made = (name, source, account) =>
    account ? devResource(name, source, () => [], void 0, void 0, "{s}", [""], declared, 0, 1)
    : devResource(name, source, () => [], void 0, void 0, "{s}", [""], declared);
  const profile = made("profile", "whoAmI", true).r, feed = made("feed", "publicFeed", false).r;
  expect([profile.settled, profile.value]).toEqual([undefined, undefined]);
  expect([feed.settled, feed.value]).toEqual([[], ["everyone"]]);
  // Unmarked, the same statement carries account A's answer: the flag is what refuses it.
  const carried = made("profile", "whoAmI", false).r;
  expect([carried.settled, carried.value]).toEqual([[], [SUBJECT]]);
});
