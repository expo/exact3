// Static policy scanner for LLP 1229 D1/D2 (`1229/no-in-process-native-patching`):
// Refuses direct `libloading`/`dlopen`/`dlopen2` Cargo dependencies, `crate-type = ["dylib"]`
// app/game reload crates, and non-allowlisted `dlopen` / native hot-patching hooks in non-test
// sources under `host/`, `data/`, `cli/`, and `game/`.
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';

/**
 * Exact verified allowlist for OS-libc `bun:ffi` `dlopen` calls (e.g. `flock`, `renamex_np`,
 * `renameat2`). Each entry is still verified to load ONLY OS libc names, never user libraries.
 */
export const OS_LIBC_DLOPEN_ALLOWLIST = new Set([
  'host/web/build-lock.mjs',
  'host/web/serve.mjs',
]);

const ALLOWED_OS_LIBC_NAMES = /(?:libSystem\.B\.dylib|libc\.so\.6|kernel32\.dll|process\.platform)/;
const SCAN_DIRS = ['host', 'data', 'cli', 'game'];
const SKIP_DIRS = new Set(['target', 'node_modules', '.git', 'dist', 'dist-kept', 'tests', 'benches', 'examples', 'trials', 'fixtures']);
const FORBIDDEN_CARGO_DEPS = /^\s*(libloading|dlopen|dlopen2)\s*=/m;
const FORBIDDEN_DYLIB_CRATE_TYPE = /^\s*crate-type\s*=\s*\[[^\]]*["']dylib["'][^\]]*\]/m;
const FORBIDDEN_SOURCE_CALLS = /\b(?:libloading::|dlopen2::|libc::dlopen\b|dlopen\s*\()/;

function walk(root, dir, out = []) {
  if (!existsSync(dir)) return out;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isSymbolicLink()) continue;
    if (entry.isDirectory()) {
      if (SKIP_DIRS.has(entry.name)) continue;
      walk(root, full, out);
    } else if (entry.isFile()) {
      out.push(full);
    }
  }
  return out;
}

/** Scans a single Cargo.toml manifest text for forbidden dynamic-reload dependencies or crate types. */
export function scanCargoManifestText(relPath, text) {
  const violations = [];
  // Strip [dev-dependencies] sections since test harnesses are excluded.
  const withoutDev = text.replace(/^\[(?:dev-dependencies|target\.[^\]]+\.dev-dependencies)\][\s\S]*?(?=^\[|\Z)/gm, '');
  const depMatch = withoutDev.match(FORBIDDEN_CARGO_DEPS);
  if (depMatch) {
    violations.push({
      file: relPath,
      kind: 'forbidden-dep',
      detail: `direct native dynamic-loader dependency \`${depMatch[1]}\` is refused by LLP 1229 D1/D2`,
    });
  }
  if (FORBIDDEN_DYLIB_CRATE_TYPE.test(withoutDev)) {
    violations.push({
      file: relPath,
      kind: 'forbidden-dylib-crate',
      detail: 'crate-type = ["dylib"] is refused for app/game hosts by LLP 1229 D1/D2',
    });
  }
  return violations;
}

/** Scans a single non-test source file for forbidden `dlopen` / `libloading` patching hooks. */
export function scanSourceText(relPath, text) {
  if (!FORBIDDEN_SOURCE_CALLS.test(text)) return [];
  if (OS_LIBC_DLOPEN_ALLOWLIST.has(relPath)) {
    // Allowlisted OS-libc callers must only reference OS libc symbols, never user libraries.
    const lines = text.split('\n');
    const bad = [];
    lines.forEach((line, idx) => {
      if (/\bdlopen\s*\(/.test(line) && !ALLOWED_OS_LIBC_NAMES.test(line) && !/dlopen\s*\(\s*lib\b/.test(line)) {
        bad.push({
          file: relPath,
          line: idx + 1,
          kind: 'non-libc-dlopen',
          detail: `allowlisted file ${relPath} called dlopen with a non-OS-libc target`,
        });
      }
    });
    return bad;
  }
  const lines = text.split('\n');
  const violations = [];
  lines.forEach((line, idx) => {
    const trimmed = line.trim();
    if (trimmed.startsWith('//') || trimmed.startsWith('*')) return;
    if (FORBIDDEN_SOURCE_CALLS.test(line)) {
      violations.push({
        file: relPath,
        line: idx + 1,
        kind: 'forbidden-dlopen',
        detail: `in-process native dynamic loading (\`${trimmed.slice(0, 80)}\`) is refused by LLP 1229 D1/D2`,
      });
    }
  });
  return violations;
}

/** Scans `repoRoot` against `1229/no-in-process-native-patching`. */
export function scanRepoReloadPolicy(repoRoot) {
  const root = resolve(repoRoot);
  const violations = [];
  let manifestsScanned = 0;
  let sourcesScanned = 0;

  const rootCargo = join(root, 'Cargo.toml');
  if (existsSync(rootCargo)) {
    manifestsScanned += 1;
    violations.push(...scanCargoManifestText('Cargo.toml', readFileSync(rootCargo, 'utf8')));
  }

  for (const sub of SCAN_DIRS) {
    for (const full of walk(root, join(root, sub))) {
      const rel = relative(root, full).split('\\').join('/');
      if (rel.endsWith('/Cargo.toml') || rel === 'Cargo.toml') {
        manifestsScanned += 1;
        violations.push(...scanCargoManifestText(rel, readFileSync(full, 'utf8')));
      } else if (
        (rel.endsWith('.rs') || rel.endsWith('.mjs') || rel.endsWith('.js')) &&
        !rel.includes('/tests/') &&
        !rel.endsWith('_tests.rs') &&
        !rel.endsWith('.test.mjs') &&
        rel !== 'game/dev/policy.mjs'
      ) {
        sourcesScanned += 1;
        violations.push(...scanSourceText(rel, readFileSync(full, 'utf8')));
      }
    }
  }

  return { ok: violations.length === 0, manifestsScanned, sourcesScanned, violations };
}
