import { assertBunVersion } from '../web/bun-pin.mjs';
assertBunVersion();
// Single-command resident control client for `/tune/` endpoints (LLP 1183.015 Rank #4).
// Usage: `bun game/dev/control.mjs --url http://127.0.0.1:8000 [--token TOK] <status|describe|changed|set|revert|save|command|watch> [args...]`

const READ_OPS = new Set(['status', 'describe', 'changed']);

/** Sends one structured control request to a running `game/dev/serve.mjs` loopback origin. */
export async function callControl({ url, token = '', op, body = {} }) {
  const origin = new URL(url).origin;
  const endpoint = `${origin}/tune/${op}`;
  const isRead = READ_OPS.has(op);
  const headers = { Origin: origin };
  if (!isRead) {
    headers['Content-Type'] = 'application/json';
    if (token) headers['X-Tune-Token'] = token;
  }
  const res = await fetch(endpoint, {
    method: isRead ? 'GET' : 'POST',
    headers,
    body: isRead ? undefined : JSON.stringify(body),
  });
  return { status: res.status, json: await res.json() };
}

/** Parses CLI args into `{ url, token, op, body }` for `callControl`. */
export function parseArgs(argv) {
  let url = '', token = '';
  const rest = [];
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--url') url = argv[++i] ?? '';
    else if (argv[i] === '--token') token = argv[++i] ?? '';
    else rest.push(argv[i]);
  }
  const [op, a, b, c] = rest;
  if (!url || !op) throw new Error('usage: bun game/dev/control.mjs --url <origin> [--token <tok>] <op> [args...]');
  if (op === 'set') return { url, token, op, body: { path: a, value: b, revision: c === undefined ? undefined : Number(c) } };
  if (op === 'revert') return { url, token, op, body: a ? { path: a, revision: b === undefined ? undefined : Number(b) } : {} };
  if (op === 'command') return { url, token, op, body: { path: a, value: b ? JSON.parse(b) : {} } };
  if (op === 'watch') return { url, token, op, body: { query: a ?? 'snapshot', entity: b ?? null, component: c ?? null } };
  return { url, token, op, body: {} };
}

if (import.meta.main) {
  const parsed = parseArgs(process.argv.slice(2));
  const { status, json } = await callControl(parsed);
  console.log(JSON.stringify(json, null, 2));
  process.exit(status < 400 && json?.ok !== false ? 0 : 1);
}
