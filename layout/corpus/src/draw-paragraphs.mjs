import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { gunzipSync } from "node:zlib";
import { parseArgs } from "node:util";

const { values } = parseArgs({
  options: {
    seed: { type: "string", default: "1186" },
    count: { type: "string", default: "8192" },
    engine: { type: "string" },
    reference: { type: "string" },
    save: { type: "string" },
    replay: { type: "string" },
    cases: { type: "string" },
    shrink: { type: "boolean" },
    floor: { type: "string" },
    verify: { type: "string" },
    "live-every": { type: "string" },
    losses: { type: "boolean" },
    stride: { type: "string", default: "1" },
  },
});
const count = Number(values.count);
const stride = Number(values.stride);
const seed = Number(values.seed);
if (
  !Number.isSafeInteger(count) || count < 1 ||
  !Number.isSafeInteger(stride) || stride < 1
)
  throw Error("count and stride must be positive integers");
if (!Number.isSafeInteger(seed) || seed < 0 || seed > 0xffffffff)
  throw Error("seed must be an unsigned 32-bit integer");
if (values.losses && !values.reference)
  throw Error("--losses requires --reference");
const liveEvery = Number(values["live-every"] ?? 0);
if (values["live-every"] && (!Number.isSafeInteger(liveEvery) || liveEvery < 1 || !values.replay))
  throw Error("--live-every requires a positive stride and a replay");
const capture = !values.replay || values.shrink || values.losses || liveEvery
  ? (await import("./drawn-page.mjs")).capture
  : null;
const encode = JSON.stringify;
const lines = (path) => {
  const data = readFileSync(path);
  return (path.endsWith(".gz") ? gunzipSync(data) : data)
    .toString()
    .trimEnd()
    .split("\n")
    .map((s) => JSON.parse(s));
};

// A production draws a sequence. Each boundary can start or end an inline;
// empty productions and nesting are independent of their neighboring atoms.
function generate(seed, count) {
  let state = seed >>> 0;
  const random = (n) => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return Math.floor((state * n) / 0x100000000);
  };
  const pick = (a) => a[random(a.length)];
  const brackets = ["[]", "{}", "()"];
  const atom = () =>
    pick([
      "x",
      "a",
      "b",
      "i",
      "W",
      "ab",
      "cd",
      "中",
      "文",
      "א",
      "ב",
      " ",
      " ",
      "\t",
      "\n",
      "~",
      "!",
    ]);
  function seq(depth, n) {
    let s = "";
    for (let i = 0; i < n; i++) {
      if (depth < 3 && random(5) === 0) {
        const b = pick(brackets);
        s += b[0] + seq(depth + 1, random(4)) + b[1];
      } else s += atom();
    }
    return s;
  }
  const unique = new Set();
  function add(row) {
    unique.add(encode(row));
  }
  // Small productions cover both sides of each atom at exact-fit widths,
  // including an earlier word and the empty production under decoration.
  for (const prefix of ["", "x "])
    for (const gap of [" ", "~", "~ ", "\n", "\t"])
      for (const [a, b] of [
        ["ab" + gap, "cd"],
        ["ab", gap + "cd"],
        ["ab" + gap[0], gap.slice(1) + "cd"],
      ])
        for (const width of [32, 40, 64])
          for (const mode of [0, 1])
            add([prefix + a + "[" + b + "]", width, mode, false]);
  for (const outer of brackets)
    for (const inner of brackets)
      for (const s of ["", " ", "~", "\n", "\t"])
        add([outer[0] + inner[0] + s + inner[1] + outer[1], 100, 0, false]);
  for (const rtl of [false, true])
    for (const width of [32, 40, 48, 50, 64]) {
      for (const code of [
        "ab~ []cd",
        "ab~[]cd",
        "ab~ [cd]",
        "ab~( cd)",
        "[WWW @] x",
        "[WWW ]@ x",
        "[WWW @ x]",
      ])
        add([code, width, 1, rtl]);
    }
  while (unique.size < count) {
    let s = seq(0, 1 + random(10));
    // Insert into any sibling sequence, including an inline's contents.
    const extras = random(4);
    for (const [bit, c] of [
      [1, "@"],
      [2, "%"],
    ])
      if (extras & bit) {
        const i = c === "%" && random(4) !== 0 ? 0 : random(s.length + 1);
        s = s.slice(0, i) + c + s.slice(i);
      }
    const width =
      random(3) === 0
        ? 1 + random(255)
        : pick([4, 16, 24, 32, 40, 48, 50, 64, 80, 96, 128, 256]);
    add([s, width, random(6), !!random(2)]);
  }
  return [...unique].slice(0, count).map((s) => JSON.parse(s));
}

function executable() {
  const build = Bun.spawnSync(
    [
      "cargo",
      "test",
      "--offline",
      "--locked",
      "--release",
      "-p",
      "exact-layout-corpus",
      "--bin",
      "exact-layout-corpus",
      "--no-run",
      "--message-format=json",
    ],
    { stderr: "inherit" },
  );
  if (build.exitCode) throw Error("paragraph reader build failed");
  return build.stdout
    .toString()
    .trim()
    .split("\n")
    .map((s) => JSON.parse(s))
    .findLast((r) => r.executable)?.executable;
}
const engine = values.engine ?? executable();
function run(bin, cases) {
  const res = Bun.spawnSync(
    [
      bin,
      "--ignored",
      "--exact",
      "controls::drawn::drawn_records",
      "--nocapture",
      "--test-threads=1",
    ],
    { stdin: Buffer.from(cases.map((c) => encode(c)).join("\n") + "\n") },
  );
  if (res.exitCode)
    throw Error(
      "paragraph reader failed: " + res.stderr.toString().slice(-1500),
    );
  const rows = res.stdout
    .toString()
    .split("\n")
    .flatMap((s) =>
      s.includes("DRAW ") ? [JSON.parse(s.slice(s.indexOf("DRAW ") + 5))] : [],
    );
  if (rows.length !== cases.length) throw Error("incomplete engine reading");
  return rows;
}
function difference(expected, actual) {
  if (actual.error) return "reading";
  if (actual.boxes.length !== expected.boxes.length)
    throw Error("authored box count changed");
  for (const key of ["frame", "pieces", "scroll", "lines", "ink"]) {
    const a = key === "ink" ? [actual] : actual.boxes,
      e = key === "ink" ? [expected] : expected.boxes;
    for (let i = 0; i < a.length; i++) {
      const l = e[i][key],
        r = a[i][key];
      if (encode(l) === encode(r)) continue;
      const scope =
        key === "ink"
          ? "ink"
          : (i === 0
              ? "paragraph"
              : e[i].pieces
                ? "inline"
                : e[i].frame
                  ? "place/float"
                  : "text") +
            " " +
            key;
      if (!l || !r || l.length !== r.length) return scope + " count";
      const u = l.flat(),
        v = r.flat();
      const j = u.findIndex((x, n) => x !== v[n]);
      return (
        scope +
        " " +
        (key === "scroll"
          ? ["width", "height"][j]
          : ["x", "y", "width", "height"][j % 4])
      );
    }
  }
  return "";
}
const cache = new Map();
function read(cases) {
  const missing = [
    ...new Map(
      cases.filter((c) => !cache.has(encode(c))).map((c) => [encode(c), c]),
    ).values(),
  ];
  for (let i = 0; i < missing.length; i += 96) {
    const chunk = missing.slice(i, i + 96);
    const current = run(engine, chunk);
    const old = values.reference ? run(values.reference, chunk) : null;
    const recorded = chunk.every((c) => saved.has(encode(c)));
    if (!recorded && !capture) throw Error("paragraph missing from the replay");
    const browser = recorded
      ? chunk.map((c) => saved.get(encode(c)))
      : capture(current.map((r) => r[0])).rows;
    for (let j = 0; j < chunk.length; j++) {
      if (old && current[j][0] !== old[j][0])
        throw Error("different authored pages");
      const head = difference(browser[j], current[j][1]);
      const base = old ? difference(browser[j], old[j][1]) : null;
      cache.set(encode(chunk[j]), {
        c: chunk[j],
        browser: browser[j],
        head,
        base,
        actual: current[j][1],
        reference: old?.[j][1],
      });
    }
  }
  return cases.map((c) => cache.get(encode(c)));
}
function reductions([s, ...args]) {
  const pairs = new Map(),
    stack = [];
  for (let i = 0; i < s.length; i++) {
    if ("[{(".includes(s[i])) stack.push(i);
    if ("]})".includes(s[i])) pairs.set(stack.pop(), i);
  }
  const result = new Set();
  for (let i = 0; i < s.length; i++) {
    if (pairs.has(i)) {
      const j = pairs.get(i);
      result.add(s.slice(0, i) + s.slice(i + 1, j) + s.slice(j + 1));
      result.add(s.slice(0, i) + s.slice(j + 1));
    } else if (!"]})".includes(s[i]))
      result.add(s.slice(0, i) + s.slice(i + 1));
  }
  return [...result].map((t) => [t, ...args]);
}
const group = (r) =>
  (r.base === null ? "" : r.base ? "reference " + r.base : "reference match") +
  " / " +
  (r.head || "match");
function minimize(rows) {
  const best = new Map();
  for (const r of rows.filter((r) => r.head || r.base)) {
    const k = group(r),
      prev = best.get(k);
    if (!prev || r.c[0].length < prev[0].length) best.set(k, r.c);
  }
  while (true) {
    const moves = [...best].map(([k, c]) => [k, reductions(c)]);
    read(moves.flatMap(([, cs]) => cs));
    let progress = false;
    for (const [k, cs] of moves)
      for (const c of cs)
        if (
          c[0].length < best.get(k)[0].length &&
          group(cache.get(encode(c))) === k
        ) {
          best.set(k, c);
          progress = true;
        }
    if (!progress) break;
  }
  for (const [kind, c] of [...best].sort())
    console.log(encode({ kind, shortest: c }));
}
const saved = new Map(
  values.replay
    ? lines(values.replay).map((r) => [encode(r.c), r.browser])
    : [],
);
const cases = values.cases
  ? lines(values.cases).map((row) => row.c ?? row)
  : generate(seed, count);
const rows = read(cases.filter((_, i) => i % stride === 0));
if (values.save)
  writeFileSync(values.save, rows.map((r) => encode(r)).join("\n") + "\n");
const matched = rows.map((r) => !r.head);
const digest = createHash("sha256").update(encode(matched)).digest("hex");
console.log(
  encode({
    seed: values.seed,
    count: rows.length,
    matched: matched.filter(Boolean).length,
    reference: values.reference ? rows.filter((r) => !r.base).length : null,
    lost: values.reference
      ? rows.filter((r) => !r.base && r.head).length
      : null,
    digest,
    captureBytes: Buffer.byteLength(
      rows.map((r) => encode(r.browser) + "\n").join(""),
    ),
  }),
);
if (values.shrink) minimize(rows);
if (values.verify) {
  const recorded = new Map(
    lines(values.verify).map((r) => [encode(r.c), r.browser]),
  );
  for (const row of rows)
    if (encode(recorded.get(encode(row.c))) !== encode(row.browser))
      throw Error("stale capture for " + encode(row.c));
}
if (liveEvery) {
  const sample = rows.filter((_, i) => i % liveEvery === 0);
  for (let i = 0; i < sample.length; i += 96) {
    const chunk = sample.slice(i, i + 96);
    const docs = run(engine, chunk.map((r) => r.c)).map(([html]) => html);
    const live = capture(docs).rows;
    for (const [j, row] of chunk.entries())
      if (encode(live[j]) !== encode(row.browser))
        throw Error("stale live sample for " + encode(row.c));
  }
  console.log(encode({ seed: values.seed, live: sample.length }));
}
if (values.floor) {
  const floor = readFileSync(values.floor, "utf8").trim();
  if (floor.length !== Math.ceil(cases.length / 4))
    throw Error("wrong paragraph floor length");
  for (let i = 0; i < rows.length; i++) {
    const index = i * stride;
    if (parseInt(floor[index >> 2], 16) & (1 << (index % 4)) && !matched[i])
      throw Error("lost paragraph " + index + " " + encode(rows[i].c));
  }
}
if (values.losses) {
  let bad = rows.filter((r) => r.base === "" && r.head).map((r) => [r.c, r]);
  while (true) {
    const next = bad.map(([, r]) => reductions(r.c));
    read(next.flat());
    const smaller = bad.map(([original, r], i) => [
      original,
      next[i]
        .map((c) => cache.get(encode(c)))
        .filter((t) => t.base === "" && t.head === r.head)
        .sort((a, b) => a.c[0].length - b.c[0].length)[0] ?? r,
    ]);
    if (smaller.every(([, r], i) => r === bad[i][1])) break;
    bad = smaller;
  }
  for (const [original, r] of bad)
    console.log(encode({ original, shortest: r.c, kind: r.head }));
}
