// Self-modifying live-reloading coding-agent TUI harness (`LLP 1211.003`).
// Demonstrates tui.hot.state, migrate, onCommit, dispose, status, onStatus,
// setAutoReload, apply, rollback, and live self-editing of both terminal.contract and app.ts.

import * as fs from "node:fs";
import * as path from "node:path";

// LIVE_VERSION_MARKER (updated by /bump-ts)
const AGENT_VERSION = "v1";

interface Turn {
  id: string;
  role: string;
  body: string;
  busy: boolean;
}

interface HarnessStore {
  nextId: number;
  turns: Turn[];
  ticks: number;
  activeJobs: number;
  themeIdx: number;
  phase: string;
  autoReload: boolean;
  canRollback: boolean;
  reloads: number;
  lastError: string;
}

const THEMES: Array<{ name: string; accent: string; bg: string }> = [
  { name: "cyan", accent: "#58a6ff", bg: "#1b2636" },
  { name: "amber", accent: "#f0b429", bg: "#2b2214" },
  { name: "emerald", accent: "#3fb950", bg: "#14291d" },
  { name: "rose", accent: "#f778ba", bg: "#2e1624" },
];

function resolveHarnessDir(): string {
  for (let i = 0; i < process.argv.length - 1; i++) {
    if (process.argv[i] === "--dir") {
      return process.argv[i + 1];
    }
  }
  const cwd = process.cwd();
  const rel = path.join(cwd, "host/tui-stub/examples/tui-live-harness");
  if (fs.existsSync(path.join(rel, "terminal.contract"))) {
    return rel;
  }
  return cwd;
}

const HARNESS_DIR = resolveHarnessDir();
const CONTRACT_FILE = path.join(HARNESS_DIR, "terminal.contract");
const APP_FILE = path.join(HARNESS_DIR, "app.ts");

function initStore(): HarnessStore {
  const st = tui.hot.status();
  return {
    nextId: 2,
    turns: [
      {
        id: "t-1",
        role: "[sys]",
        body: `Live harness booted (${AGENT_VERSION}, hot=${tui.hot.enabled}, dir=${HARNESS_DIR}). Type /help or edit terminal.contract / app.ts live!`,
        busy: false,
      },
    ],
    ticks: 0,
    activeJobs: 0,
    themeIdx: 0,
    phase: st.phase,
    autoReload: st.autoReload,
    canRollback: st.canRollback,
    reloads: st.reloadsInVm,
    lastError: "",
  };
}

const store: HarnessStore = tui.hot.state<HarnessStore>(
  "harness",
  initStore,
  (prev: unknown) => {
    const p = prev as Partial<HarnessStore> | null;
    const base = initStore();
    if (!p || typeof p !== "object") return base;
    return {
      ...base,
      ...p,
      turns: Array.isArray(p.turns) ? p.turns : base.turns,
    };
  },
);

function appendTurn(role: string, body: string, busy = false): string {
  const id = `t-${store.nextId++}`;
  store.turns.push({ id, role, body, busy });
  tui.invalidate("getState");
  return id;
}

function updateTurn(id: string, body: string, busy: boolean): void {
  const found = store.turns.find((t) => t.id === id);
  if (found) {
    found.body = body;
    found.busy = busy;
    tui.invalidate("getState");
  }
}

// Track live reload status in the harness header bar.
const unsubStatus = tui.hot.onStatus((s) => {
  store.phase = s.phase;
  store.autoReload = s.autoReload;
  store.canRollback = s.canRollback;
  store.reloads = s.reloadsInVm;
  store.lastError =
    s.lastError && s.lastError.length > 0
      ? s.lastError.map((d) => `${d.id}: ${d.message}`).join(" | ")
      : "";
  tui.invalidate("getState");
});

// Heartbeat interval cleaned up via tui.hot.dispose so reloads never leak timers.
const heartbeat = setInterval(() => {
  store.ticks += 1;
  tui.invalidate("getState");
}, 1000);

tui.hot.onCommit(() => {
  const st = tui.hot.status();
  store.phase = st.phase;
  store.autoReload = st.autoReload;
  store.canRollback = st.canRollback;
  store.reloads = st.reloadsInVm;
  if (tui.hot.generation > 0) {
    appendTurn(
      "[hot]",
      `Committed live reload -> gen ${tui.hot.generation} (${AGENT_VERSION}, total reloads=${st.reloadsInVm})`,
    );
  }
});

tui.hot.dispose(() => {
  clearInterval(heartbeat);
  unsubStatus();
});

function patchContractTheme(themeName: string): string {
  if (!fs.existsSync(CONTRACT_FILE)) {
    return `terminal.contract not found at ${CONTRACT_FILE}`;
  }
  let theme = THEMES.find((t) => t.name === themeName);
  if (!theme) {
    store.themeIdx = (store.themeIdx + 1) % THEMES.length;
    theme = THEMES[store.themeIdx];
  } else {
    store.themeIdx = THEMES.indexOf(theme);
  }
  const src = fs.readFileSync(CONTRACT_FILE, "utf8");
  const updated = src
    .replace(
      /(\/\/ LIVE_THEME_HEADER[^\n]*\n\s*row justify-content="space-between" background-color=")#[0-9a-fA-F]{6}(")/,
      `$1${theme.bg}$2`,
    )
    .replace(
      /(text "[^"]+" font-weight=700 color=")#[0-9a-fA-F]{6}(" testId="title")/,
      `$1${theme.accent}$2`,
    );
  fs.writeFileSync(CONTRACT_FILE, updated, "utf8");
  return `Patched terminal.contract header theme -> ${theme.name} (${theme.accent})`;
}

function patchContractTitle(newTitle: string): string {
  if (!fs.existsSync(CONTRACT_FILE)) {
    return `terminal.contract not found at ${CONTRACT_FILE}`;
  }
  const safe = newTitle.replace(/"/g, "'").trim();
  const src = fs.readFileSync(CONTRACT_FILE, "utf8");
  const updated = src.replace(
    /(text ")[^"]+(" font-weight=700 color="#[0-9a-fA-F]{6}" testId="title")/,
    `$1${safe}$2`,
  );
  fs.writeFileSync(CONTRACT_FILE, updated, "utf8");
  return `Patched terminal.contract title -> "${safe}"`;
}

function bumpAppVersion(): string {
  if (!fs.existsSync(APP_FILE)) {
    return `app.ts not found at ${APP_FILE}`;
  }
  const src = fs.readFileSync(APP_FILE, "utf8");
  const m = src.match(/const AGENT_VERSION = "v(\d+)";/);
  const next = m ? Number(m[1]) + 1 : 2;
  const updated = src.replace(
    /const AGENT_VERSION = "v\d+";/,
    `const AGENT_VERSION = "v${next}";`,
  );
  fs.writeFileSync(APP_FILE, updated, "utf8");
  return `Self-modified app.ts -> AGENT_VERSION = "v${next}"`;
}

function injectBrokenWireReturn(): string {
  if (!fs.existsSync(APP_FILE)) {
    return `app.ts not found at ${APP_FILE}`;
  }
  const src = fs.readFileSync(APP_FILE, "utf8");
  const updated = src.replace(
    /^export function getState\(\) \{/m,
    `export function getState() {\n  return 42 as any; // INTENTIONAL_BREAK`,
  );
  fs.writeFileSync(APP_FILE, updated, "utf8");
  return "Injected broken wire return into app.ts — watch 500ms probation auto-rollback!";
}

function startSimulatedStream(prompt: string): void {
  store.activeJobs += 1;
  const tid = appendTurn("[agent]", `Streaming response to "${prompt}" ... [0%]`, true);
  let step = 1;
  const timer = setInterval(() => {
    step += 1;
    if (step < 5) {
      updateTurn(tid, `Streaming response to "${prompt}" ... [${step * 20}%]`, true);
    } else {
      clearInterval(timer);
      store.activeJobs = Math.max(0, store.activeJobs - 1);
      updateTurn(
        tid,
        `Done (${AGENT_VERSION}): completed "${prompt}" cleanly without losing scrollback.`,
        false,
      );
    }
  }, 450);
}

export function getState() {
  return {
    bannerTitle: "EXACT3 LIVE HARNESS",
    agentVersion: AGENT_VERSION,
    gen: tui.hot.generation,
    phase: store.phase,
    autoReload: store.autoReload,
    canRollback: store.canRollback,
    reloads: store.reloads,
    ticks: store.ticks,
    activeJobs: store.activeJobs,
    lastError: store.lastError,
    turns: store.turns,
  };
}

export function submitPrompt(raw: string) {
  const input = raw.trim();
  if (!input) {
    return { ok: true };
  }
  appendTurn("[you]", input);

  if (input === "/help") {
    appendTurn(
      "[help]",
      "/theme <cyan|amber|emerald|rose|next> | /title <text> | /bump-ts | /stream <msg> | /pause | /resume | /apply | /rollback | /overlay <auto|errors-only|off> | /break-ts | /quit",
    );
    return { ok: true };
  }
  if (input.startsWith("/overlay")) {
    const mode = input.slice(8).trim();
    if (mode === "auto" || mode === "errors-only" || mode === "off") {
      tui.hot.setOverlay(mode);
      appendTurn("[hot]", `Host reload overlay set to "${mode}".`);
    } else {
      appendTurn("[help]", `Current overlay="${tui.hot.status().overlay}". Usage: /overlay <auto|errors-only|off>`);
    }
    return { ok: true };
  }
  if (input === "/quit" || input === "/exit") {
    process.exit(0);
    return { ok: true };
  }
  if (input.startsWith("/theme")) {
    const arg = input.slice(6).trim() || "next";
    appendTurn("[edit]", patchContractTheme(arg));
    return { ok: true };
  }
  if (input.startsWith("/title ")) {
    appendTurn("[edit]", patchContractTitle(input.slice(7)));
    return { ok: true };
  }
  if (input === "/bump-ts") {
    appendTurn("[edit]", bumpAppVersion());
    return { ok: true };
  }
  if (input === "/break-ts") {
    appendTurn("[edit]", injectBrokenWireReturn());
    return { ok: true };
  }
  if (input === "/pause") {
    tui.hot.setAutoReload(false);
    appendTurn("[hot]", "Auto-reload paused. Edits will stage until /apply or Ctrl+Alt+R.");
    return { ok: true };
  }
  if (input === "/resume") {
    tui.hot.setAutoReload(true);
    appendTurn("[hot]", "Auto-reload resumed.");
    return { ok: true };
  }
  if (input === "/apply") {
    tui.hot.apply().then((res) => {
      appendTurn(
        "[hot]",
        `apply() -> ok=${res.ok} gen=${res.generation} rolledBack=${res.rolledBack} (${res.durationMs}ms)`,
      );
    });
    return { ok: true };
  }
  if (input === "/rollback") {
    tui.hot.rollback().then((res) => {
      appendTurn(
        "[hot]",
        `rollback() -> ok=${res.ok} gen=${res.generation} rolledBack=${res.rolledBack}`,
      );
    });
    return { ok: true };
  }
  if (input.startsWith("/stream ")) {
    startSimulatedStream(input.slice(8).trim());
    return { ok: true };
  }

  appendTurn(
    "[agent]",
    `[${AGENT_VERSION} gen=${tui.hot.generation}] Received "${input}". Try /theme amber, /bump-ts, or edit terminal.contract directly!`,
  );
  return { ok: true };
}
