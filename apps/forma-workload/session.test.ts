import { expect, test } from "bun:test";
import { readFileSync, existsSync } from "node:fs";
import { createHash } from "node:crypto";

const root = process.env.FIXTURE_ROOT ? new URL(`file://${process.env.FIXTURE_ROOT}/apps/`) : new URL("../", import.meta.url);
const read = (file: URL) => readFileSync(file, "utf8");
const sha256 = (input: string | Buffer) => createHash("sha256").update(input).digest("hex");
const session = Bun.TOML.parse(read(new URL("forma-workload/session.toml", root))) as any;

function target(row: any) {
  expect(session.apps).toContain(row.app);
  const file = new URL(`${row.app}/${row.file}`, root);
  expect(existsSync(file), `${row.app}/${row.file}`).toBe(true);
  const source = read(file);
  expect([row.node, row.token, row.component].filter(Boolean).length).toBe(1);
  if (row.node) expect(source).toContain(`testId="${row.node}"`);
  if (row.token) expect(source).toMatch(new RegExp(`^  ${row.token.replaceAll(".", "\\.")}(?::[^=]+)? = `, "m"));
  if (row.component) expect(source).toMatch(new RegExp(`^component ${row.component}[:(]`, "m"));
}

test("the Forma session binds every target, budget, edit class and brief baseline", () => {
  expect(new Set(session.step.map((s: any) => s.id)).size).toBe(session.step.length);
  const used = new Set<string>();
  for (const step of session.step) {
    target(step);
    const budget = session.classes[step.edit_class];
    expect(budget, step.id).toBeDefined();
    expect(step.p50_ms).toBe(budget.p50_ms);
    expect(step.p95_ms).toBe(budget.p95_ms);
    expect(step.final_value).toBe("the final value is always delivered");
    expect(step.expected.length).toBeGreaterThan(0);
    used.add(step.edit_class);
  }
  expect([...used].sort()).toEqual(Object.keys(session.classes).sort());
  expect(session.classes.paint.examples).toEqual(["colour", "shadow", "opacity"]);
  expect(session.classes.layout_or_type.examples).toEqual(["length", "type size", "typed padding"]);
  for (const brief of session.brief) {
    target(brief);
    expect(brief.acceptance.length).toBeGreaterThan(0);
    for (const baseline of brief.baseline) expect(session.baseline[baseline]).toBeDefined();
  }
  expect(session.review.states).toEqual(expect.arrayContaining(["empty", "error", "loading", "large text", "dark"]));
  expect(session.review.hosts).toContain("iOS simulator");
});


test("the native sample identifies the simulator and the observed typed edit", () => {
  expect(session.status).toContain("iOS simulator");
  const spacing = session.step.find((step: any) => step.id === "typed-spacing");
  expect(spacing.ios).toMatch(/padding diff.*replay.*remount/);
  expect(spacing.ios).not.toContain("resolved sides");
  expect(session.ios_reading.classes.layout_or_type.steps).toContain(spacing.id);
});

function webReadingFailures(reading: any): string[] {
  const failures: string[] = [];
  const require = (holds: boolean, why: string) => { if (!holds) failures.push(why); };
  const profiles = ["unthrottled", "mobile_lab"];
  const ids = session.step.map((step: any) => step.id);
  require(Object.keys(reading.steps).sort().join(",") === [...ids].sort().join(","), "reading must name all declared steps");
  for (const { id, values, app, edit_class: editClass, p50_ms: p50, p95_ms: p95 } of session.step) {
    const step = reading.steps[id];
    require(Boolean(step?.source && step.detail), `${id} must name what happened and where`);
    if (!step) continue;
    if (step.status === "ran") {
      for (const profile of profiles) {
        const { samples_ms: samples, median_ms: median, p95_ms: tail, status } = step[profile];
        require(samples.length === 5 && samples.every((ms: number) => ms > 0), `${id}/${profile} needs five positive samples`);
        const ordered = [...samples].sort((a, b) => a - b);
        require(median === ordered[2] && tail === ordered[4], `${id}/${profile} must report the sample median and nearest-rank p95`);
        if (editClass !== "none") {
          require(status === (median > p50 || tail > p95 ? "over" : "within"), `${id}/${profile} must use both of its E4 budgets`);
        }
      }
    } else if (step.status === "refused") {
      require(Boolean(step.refusal), `${id} must retain the refusal`);
      if (app === "duo-lab") {
        require(Boolean(step.command?.length && step.diagnostic), `${id} must name its refusal command and diagnostic`);
        require(Boolean(step.file && /^[0-9a-f]{64}$/.test(step.before_sha256) &&
          step.before_sha256 === step.after_sha256), `${id} must prove the refused write left the input digest unchanged`);
      }
      if (values) {
        require(step.sample_values.join(",") === values.join(",") && Boolean(step.final_presented && step.gesture_refusal), `${id} must record every sample and the settled value`);
        require(Boolean(step.sample_dispatch) && step.presented_samples_per_repeat === 0, `${id} must distinguish refused samples from presented values`);
        for (const profile of profiles) {
          const { refusal_median_ms: medians, refusal_p95_ms: tails } = step[profile];
          require(medians.length === values.length && tails.length === values.length, `${id}/${profile} needs all refusal latencies`);
        }
      }
    } else if (step.status === "no operation") {
      require(Boolean(step.need && step.command?.length), `${id} must name the missing verb or option and the command tried`);
    } else {
      require(step.status === "blocked" && reading.duo_lab.steps.includes(id) &&
        step.blocked_by === "web_reading.duo_lab.refusal" &&
        step.source.split("; ")[0] === reading.duo_lab.source, `${id} must name its launch dependency`);
    }
  }
  for (const className of Object.keys(session.classes)) {
    const ids = session.step.filter((s: any) => s.edit_class === className && reading.steps[s.id]?.status === "ran").map((s: any) => s.id);
    const population = (record: any, samples: number) => {
      require(record.count === ids.length * samples && record.steps.join(",") === ids.join(","), `${className} must count only measured steps`);
      if (record.count && className !== "none") {
        const { p50_ms: p50, p95_ms: p95 } = session.classes[className];
        const status = record.median_ms > p50 || record.p95_ms > p95 ? "over" : "within";
        require(record.status === status, `${className} must use both of its E4 budgets`);
      }
    };
    population(reading.classes[className], 10);
    for (const profile of profiles) population(reading.profiles[profile].classes[className], 5);
  }
  return failures;
}

const duoInputFiles = [
  "app.json", "app.contract", "arrangement.contract", "arrangement-view.contract", "app.forma",
  "rust/Cargo.toml", "rust/src/lib.rs", "rust/src/tests.rs",
];

function sourceDigestFailures(reading: any): string[] {
  const starter = read(new URL("forma-starter/app.contract", root));
  const sources = reading.source;
  const checks: [string, string, string][] = [
    ["forma-starter/app.contract", sources.starter_input_sha256, sha256(starter)],
    ["forma-starter/app.contract (spacing)", sources.starter_spacing_sha256,
      sha256(starter.replace('testId="starter", padding=12', 'testId="starter", padding=16'))],
    ["forma-starter/app.forma", sources.starter_forma_sha256,
      sha256(readFileSync(new URL("forma-starter/app.forma", root)))],
    ...duoInputFiles.map((file): [string, string, string] => [
      'duo-lab/' + file, reading.duo_lab.inputs?.[file],
      sha256(readFileSync(new URL("duo-lab/" + file, root))),
    ]),
  ];
  return checks.filter(([, recorded, actual]) => recorded !== actual)
    .map(([path, recorded]) => recorded ? `${path}: SHA-256 differs from the web reading` :
      `${path}: the web reading has no SHA-256`);
}

test("the web reading covers every step in both browser profiles", () => {
  expect(webReadingFailures(session.web_reading)).toEqual([]);
  expect(sourceDigestFailures(session.web_reading)).toEqual([]);
});

test("a missing layout sample and an incorrect E4 status are refused", () => {
  const seeded = structuredClone(session.web_reading);
  seeded.steps["typed-spacing"].mobile_lab.samples_ms.pop();
  const row = seeded.profiles.mobile_lab.classes.layout_or_type;
  row.status = row.status === "within" ? "over" : "within";
  expect(webReadingFailures(seeded)).toEqual([
    "typed-spacing/mobile_lab needs five positive samples",
    "typed-spacing/mobile_lab must report the sample median and nearest-rank p95",
    "layout_or_type must use both of its E4 budgets",
  ]);
});

test("a changed Duo Lab manifest digest is refused", () => {
  const seeded = structuredClone(session.web_reading);
  seeded.duo_lab.inputs["app.json"] = "0".repeat(64);
  expect(sourceDigestFailures(seeded)).toEqual(["duo-lab/app.json: SHA-256 differs from the web reading"]);
});

test("a write refusal must keep the file digest and name the command", () => {
  const seeded = structuredClone(session.web_reading);
  seeded.steps["lab-spacing"] = {
    status: "refused",
    source: "apps/duo-lab/arrangement.contract:31",
    detail: "The authored gap is an expression.",
    diagnostic: "session.refused",
    refusal: "Change the source expression.",
    file: "arrangement.contract",
    before_sha256: seeded.duo_lab.inputs["arrangement.contract"],
    after_sha256: "0".repeat(64),
  };
  expect(webReadingFailures(seeded)).toEqual([
    "lab-spacing must name its refusal command and diagnostic",
    "lab-spacing must prove the refused write left the input digest unchanged",
  ]);
});

test("the spacing edit and its inverse keep the panes route selected", () => {
  let url = "/";
  for (const step of session.step) {
    if (step.url) url = step.url;
    if (step.id === "select-panes") {
      expect(step.component).toBe("ArrangementScreen");
      expect(step.target).toBe("the mounted node that owns gap in the unanchored copy");
      expect(step.expected).toBe(
        "Navigate both live copies to /panes and select the node that owns the unanchored ArrangementScreen's gap, by point or node number (its test id is computed); the selection survives the spacing edit and its undo.",
      );
    }
    if (step.id === "lab-spacing") expect(step.operation).toBe("typed edit of the selection");
    if (step.id === "lab-spacing" || step.id === "undo-spacing") {
      expect(url, step.id).toBe("/panes");
      expect(step.component).toBe("ArrangementScreen");
    }
  }
});

test("the accessibility brief removes and restores the accepted icon name", () => {
  const brief = session.brief.find((b: any) => b.id === "accessibility-fix");
  const source = read(new URL(`${brief.app}/${brief.file}`, root));
  const block = source.split(`testId="${brief.node}"`)[1].split(/\n(?=      \S)/)[0];
  const name = ` aria-label="${brief.name_after}"`;
  expect(brief.name_before).toBe("");
  expect(brief.name_after.length).toBeGreaterThan(0);
  expect(block).toContain(name);
  const unnamed = block.replace(name, "");
  expect(unnamed).not.toMatch(/aria-label=|text /);
  expect(unnamed).toContain("aria-hidden=true");
  expect(brief.acceptance).toContain(brief.name_after);
});

test("the list-detail layout brief targets the fold route and both content panes", () => {
  const brief = session.brief.find((b: any) => b.id === "list-detail-layout");
  expect(brief).toBeDefined();
  expect(brief.url).toBe("/");
  expect(brief.node).toBe("item-list");
  expect(brief.related_nodes).toContain("detail-scroll");
  expect(brief.acceptance).toContain("ItemList");
  expect(brief.acceptance).toContain("Detail");
  expect(session.brief.find((b: any) => b.id === "responsive-change").url).toBe("/panes");
});

test("compiled session targets belong to the selected route", () => {
  const result = Bun.spawnSync(["cargo", "test", "--locked", "-q", "-p", "exact-fixture-workload", "--test", "session"], {
    cwd: new URL("../../", import.meta.url).pathname,
    env: process.env,
  });
  expect(result.exitCode, new TextDecoder().decode(result.stderr) + new TextDecoder().decode(result.stdout)).toBe(0);
}, 60000);
