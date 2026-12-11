// Unified dual-mode interactive agent playtest CLI (LLP 1183.027).
//
// Headless fast mode (persistent JSONL over stdio, 100x-1000x real time):
//   bun game/dev/playtest.mjs --bin "<cmd>" <op> [args...]
//   bun game/dev/playtest.mjs --bin "<cmd>" --script <file.jsonl|->
//
// Live dev-host mode (freezes/steps a live browser via game/dev/serve.mjs `/tune/playtest`):
//   bun game/dev/playtest.mjs --url http://127.0.0.1:8000 [--token TOK] <op> [args...]

import { assertBunVersion } from '../web/bun-pin.mjs';
import { readFileSync } from 'node:fs';
import { callControl } from './control.mjs';

assertBunVersion();

const LIVE_SUPPORTED_OPS = new Set(['clock', 'step', 'observe', 'input', 'checkpoint', 'restore', 'batch']);

/** Builds one normalized JSONL playtest request object from CLI verb tokens. */
export function buildRequest(rest) {
  const [op, a, b, c] = rest;
  if (!op) throw new Error('missing op; expected clock|step|run-until|input|observe|checkpoint|restore|export-drive|batch');
  if (op === 'pause') return { op: 'clock', mode: 'held' };
  if (op === 'resume') return { op: 'clock', mode: 'live' };
  if (op === 'clock') return { op: 'clock', mode: a ?? 'held' };
  if (op === 'step') return { op: 'step', ticks: Number(a ?? 1) };
  if (op === 'run-until' || op === 'run_until') {
    if (!a) throw new Error('run-until requires a JSON stop predicate');
    return { op: 'run_until', stop: JSON.parse(a), ...(b ? { max_ticks: Number(b) } : {}) };
  }
  if (op === 'observe') return { op: 'observe', ...(a ? { mask: a.split(',').filter(Boolean) } : {}) };
  if (op === 'input') {
    if (!a) throw new Error('input requires kind (press|release|release_all|reset_input|tap|axis|pointer|drag|flick|detent_drag|longpress|click_owner|message)');
    if (a === 'press' || a === 'release') return { op: 'input', kind: a, action: b, ...(c !== undefined ? { player: Number(c) } : {}) };
    if (a === 'tap') return { op: 'input', kind: 'tap', action: b, hold_ticks: c !== undefined ? Number(c) : 1 };
    if (a === 'release_all' || a === 'release-all') return { op: 'input', kind: 'release_all', ...(b !== undefined ? { player: Number(b) } : {}) };
    if (a === 'reset_input' || a === 'reset-input') return { op: 'input', kind: 'reset_input', ...(b !== undefined ? { player: Number(b) } : {}) };
    if (a === 'detent-drag') return { op: 'input', kind: 'detent_drag', ...(b ? JSON.parse(b) : {}) };
    if (a === 'axis') return { op: 'input', kind: 'axis', name: b, value: JSON.parse(c ?? '[0,0]') };
    return { op: 'input', kind: a, ...(b ? JSON.parse(b) : {}) };
  }
  if (op === 'checkpoint' || op === 'restore') return { op, name: a ?? '' };
  if (op === 'export-drive' || op === 'export_drive') return { op: 'export_drive' };
  if (op === 'export-save' || op === 'export_save') return { op: 'export_save' };
  if (op === 'export-capsule' || op === 'export_capsule') return { op: 'export_capsule' };
  if (op === 'replay-capsule' || op === 'replay_capsule') {
    if (!a) throw new Error('replay-capsule requires base64 capsule bytes');
    return { op: 'replay_capsule', capsule_b64: a, ...(b !== undefined ? { baseline_capsule_b64: b } : {}) };
  }
  if (op === 'verify-held-save' || op === 'verify_held_save') {
    if (!a) throw new Error('verify-held-save requires base64 save bytes');
    return {
      op: 'verify_held_save',
      save_b64: a,
      ...(b !== undefined ? { ticks: Number(b) } : {}),
      ...(c ? JSON.parse(c) : {}),
    };
  }
  if (op === 'pick-pixel' || op === 'pick_pixel') {
    if (a === undefined || b === undefined) throw new Error('pick-pixel requires x and y coordinates');
    return { op: 'pick_pixel', x: Number(a), y: Number(b), ...(c !== undefined ? { view: Number(c) } : {}) };
  }
  if (op === 'batch') return { op: 'batch', ...JSON.parse(a ?? '{"steps":[]}') };
  if (op === 'raw') return JSON.parse(a ?? '{}');
  throw new Error(`unknown playtest op '${op}'`);
}

/** Parses CLI arguments into `{ mode, bin, url, token, script, request }`. */
export function parsePlaytestArgs(argv) {
  let bin = '', url = '', token = '', script = '', gestureId = '';
  const rest = [];
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--bin') bin = argv[++i] ?? '';
    else if (argv[i] === '--url') url = argv[++i] ?? '';
    else if (argv[i] === '--token') token = argv[++i] ?? '';
    else if (argv[i] === '--script') script = argv[++i] ?? '';
    else if (argv[i] === '--gesture-id') gestureId = argv[++i] ?? '';
    else rest.push(argv[i]);
  }
  if ((bin && url) || (!bin && !url)) {
    throw new Error('usage: bun game/dev/playtest.mjs (--bin "<cmd>" | --url <origin> [--token <tok>]) [--script <file|->] [--gesture-id <id>] <op> [args...]');
  }
  const request = script ? null : buildRequest(rest);
  if (gestureId && request && request.op === 'input') {
    request.gesture_id = gestureId;
  }
  return { mode: bin ? 'bin' : 'url', bin, url, token, script, request };
}

/** Sends one playtest request to a live `game/dev/serve.mjs` origin with explicit capability enforcement. */
export async function runLiveRequest({ url, token = '', request, customHook = false }) {
  if (!customHook && !LIVE_SUPPORTED_OPS.has(request?.op)) {
    return {
      status: 400,
      json: {
        ok: false,
        refused: 'unsupported_in_live_mode',
        phase: 'validate',
        may_have_applied: false,
        message: `op '${request?.op ?? ''}' is headless-only; fix: run with --bin or wire game.playtest`,
      },
    };
  }
  return await callControl({ url, token, op: 'playtest', body: request });
}

/** Splits a command string into argv tokens respecting single/double quotes. */
function splitCmd(cmd) {
  if (Array.isArray(cmd)) return cmd;
  const out = [];
  let cur = '', quote = '';
  for (let i = 0; i < cmd.length; i++) {
    const ch = cmd[i];
    if (quote) {
      if (ch === quote) quote = '';
      else cur += ch;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (/\s/.test(ch)) {
      if (cur) { out.push(cur); cur = ''; }
    } else {
      cur += ch;
    }
  }
  if (cur) out.push(cur);
  return out;
}

/** Runs one or more JSONL requests against a single warm headless `--bin` child process. */
export async function runBinRequests({ bin, requests, timeoutMs = 0 }) {
  const parts = splitCmd(bin);
  const proc = Bun.spawn(parts, { stdin: 'pipe', stdout: 'pipe', stderr: 'pipe' });
  const payload = `${requests.map(r => JSON.stringify(r)).join('\n')}\n`;
  proc.stdin.write(payload);
  proc.stdin.end();
  let timedOut = false;
  let timer = null;
  const finish = Promise.all([
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
    proc.exited,
  ]);
  if (timeoutMs > 0) {
    timer = setTimeout(() => {
      timedOut = true;
      try { proc.kill('SIGKILL'); } catch {}
    }, timeoutMs);
  }
  const [stdout, stderr, code] = await finish;
  if (timer) clearTimeout(timer);
  const lines = [];
  for (const raw of stdout.split('\n').map(l => l.trim()).filter(Boolean)) {
    try { lines.push(JSON.parse(raw)); } catch { lines.push({ ok: false, raw }); }
  }
  return { code, lines, stderr, timedOut };
}

if (import.meta.main) {
  const parsed = parsePlaytestArgs(process.argv.slice(2));
  const requests = parsed.script
    ? (parsed.script === '-' ? readFileSync(0, 'utf8') : readFileSync(parsed.script, 'utf8'))
        .split('\n').map(l => l.trim()).filter(Boolean).map(l => JSON.parse(l))
    : [parsed.request];

  if (parsed.mode === 'bin') {
    const { code, lines, stderr } = await runBinRequests({ bin: parsed.bin, requests });
    if (stderr.trim()) console.error(stderr.trim());
    for (const r of lines) console.log(JSON.stringify(r));
    const allOk = code === 0 && lines.length === requests.length && lines.every(r => r?.ok !== false);
    process.exit(allOk ? 0 : 1);
  } else {
    let ok = true;
    for (const req of requests) {
      const { status, json } = await runLiveRequest({ url: parsed.url, token: parsed.token, request: req });
      console.log(JSON.stringify(json));
      if (status >= 400 || json?.ok === false) { ok = false; break; }
    }
    process.exit(ok ? 0 : 1);
  }
}
