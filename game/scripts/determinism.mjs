// Static determinism & transcendental checker for exact3 simulation crates (LLP 1183.015 Rank #11).
// Usage: `bun game/scripts/determinism.mjs [--json] <file-or-dir>...`
import { assertBunVersion } from '../web/bun-pin.mjs';
import { readdir, readFile, stat } from 'node:fs/promises';
import { join, relative } from 'node:path';

assertBunVersion();

const RULES = [
  {
    id: 'nondet-transcendental',
    re: /\.(sin|cos|tan|asin|acos|atan|atan2|sinh|cosh|tanh|exp|exp2|ln|log|log2|log10|powf|cbrt|hypot)\s*\(/,
    fix: 'use exact_game_core::math::* (libm-backed deterministic math) instead of libm/std float methods',
  },
  {
    id: 'nondet-hash-collection',
    re: /\b(HashMap|HashSet)\b/,
    fix: 'use exact_game_data::{KeyMap, OrderedMap} in game crates (required by web build-ledger) or BTreeMap/BTreeSet in host tools',
  },
  {
    id: 'nondet-wall-clock',
    re: /\b(SystemTime::now|Instant::now)\s*\(/,
    fix: 'read simulation tick/dt instead of host wall clocks inside simulation code',
  },
  {
    id: 'nondet-rng',
    re: /\b(thread_rng|random::<|OsRng|fastrand::)\b/,
    fix: 'use World::roll(key, purpose) for deterministic stateless chance',
  },
  {
    id: 'nondet-thread-local',
    re: /\bthread_local!\s*\{/,
    fix: 'store simulation state in components or resources; no process/thread globals',
  },
];

/** Scans Rust `source` for non-deterministic calls, skipping comments, `#[cfg(test)]` blocks, and `// exact:nondet-ok`. */
export function scanSource(source, file = '<memory>') {
  const lines = source.split('\n');
  const violations = [];
  let inBlockComment = false;
  let pendingCfgTest = false;
  let cfgTestDepth = 0;

  for (let i = 0; i < lines.length; i++) {
    const raw = lines[i];
    if (raw.includes('exact:nondet-ok')) continue;

    // Strip block comments and line comments without disturbing string tracking for our simple rules.
    let line = '';
    for (let j = 0; j < raw.length; ) {
      if (inBlockComment) {
        if (raw[j] === '*' && raw[j + 1] === '/') { inBlockComment = false; j += 2; }
        else j++;
      } else if (raw[j] === '/' && raw[j + 1] === '*') {
        inBlockComment = true; j += 2;
      } else if (raw[j] === '/' && raw[j + 1] === '/') {
        break;
      } else {
        line += raw[j++];
      }
    }

    const trimmed = line.trim();
    if (cfgTestDepth > 0) {
      for (const ch of line) {
        if (ch === '{') cfgTestDepth++;
        else if (ch === '}') cfgTestDepth = Math.max(0, cfgTestDepth - 1);
      }
      continue;
    }
    if (/^#\[cfg\(test\)\]/.test(trimmed)) {
      pendingCfgTest = true;
      continue;
    }
    if (pendingCfgTest) {
      const opens = (line.match(/\{/g) ?? []).length;
      const closes = (line.match(/\}/g) ?? []).length;
      if (opens > 0) {
        cfgTestDepth = Math.max(0, opens - closes);
        pendingCfgTest = false;
      } else if (trimmed.endsWith(';')) {
        pendingCfgTest = false;
      }
      continue;
    }

    // Ignore string literals when matching API calls.
    const codeOnly = line.replace(/"(?:\\.|[^"\\])*"/g, '""');
    for (const rule of RULES) {
      const match = rule.re.exec(codeOnly);
      if (match) {
        violations.push({
          file,
          line: i + 1,
          rule: rule.id,
          token: match[0].trim(),
          fix: rule.fix,
        });
      }
    }
  }
  return violations;
}

async function collectRustFiles(target, out) {
  const info = await stat(target);
  if (info.isFile()) {
    if (target.endsWith('.rs')) out.push(target);
    return;
  }
  for (const entry of await readdir(target, { withFileTypes: true })) {
    if (entry.name === 'target' || entry.name === 'tests' || entry.name.startsWith('.')) continue;
    const full = join(target, entry.name);
    if (entry.isDirectory()) await collectRustFiles(full, out);
    else if (entry.name.endsWith('.rs')) out.push(full);
  }
}

/** Scans one or more Rust files or crate directories and returns `{ ok, filesScanned, violations }`. */
export async function scanPaths(targets, baseDir = process.cwd()) {
  const files = [];
  for (const t of targets) await collectRustFiles(t, files);
  files.sort();
  const violations = [];
  for (const file of files) {
    const src = await readFile(file, 'utf8');
    violations.push(...scanSource(src, relative(baseDir, file) || file));
  }
  return { ok: violations.length === 0, filesScanned: files.length, violations };
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  const asJson = args.includes('--json');
  const paths = args.filter(a => a !== '--json');
  if (paths.length === 0) {
    console.error('usage: bun game/scripts/determinism.mjs [--json] <file-or-dir>...');
    process.exit(2);
  }
  const result = await scanPaths(paths);
  if (asJson) {
    console.log(JSON.stringify(result, null, 2));
  } else if (result.ok) {
    console.log(`determinism-check passed (${result.filesScanned} Rust files clean)`);
  } else {
    for (const v of result.violations) {
      console.error(`${v.file}:${v.line}: [${v.rule}] "${v.token}" — fix: ${v.fix}`);
    }
  }
  process.exit(result.ok ? 0 : 1);
}
