// Stable keyed Cargo build cache and incremental single-crate compilation for `game dev`
// (LLP 1183.008.007 U6, LLP 1183.009 O17, LLP 1229 D4 Slice 2).
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, realpathSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { cargoEnv } from './line.mjs';

/** Short deterministic key for a build configuration `(engineCommit, profile, target)`. */
export function buildCacheKey({ engineCommit, profile = 'dev', target = 'host' }) {
  return createHash('sha256')
    .update(`${engineCommit}\0${profile}\0${target}`)
    .digest('hex')
    .slice(0, 16);
}

/**
 * Root cache directory for a game's dev snapshots, keyed target dirs, and immutable generations.
 * Lives strictly outside `game/` so it never dirties `line.mjs` `OUTPUTS.names` or `fs.watch`.
 */
export function devCacheRoot(gameDir, env = process.env) {
  const canonical = realpathSync(resolve(gameDir));
  const id = createHash('sha256').update(canonical).digest('hex').slice(0, 16);
  const base =
    env.EXACT_GAME_DEV_CACHE ||
    join(env.XDG_CACHE_HOME || join(homedir(), '.cache'), 'exact3-game-dev');
  return join(base, id);
}

/**
 * Builds the Cargo environment for compiling a frozen snapshot against a stable keyed target dir,
 * preserving `cargoEnv` isolation (`CARGO_ENCODED_RUSTFLAGS`, `--locked`, toolchain file).
 */
export function snapshotCargoEnv(game, { targetDir, flags = [], env = process.env }) {
  const base = cargoEnv({ ...game, own: true }, flags, env);
  return {
    ...base,
    CARGO_TARGET_DIR: resolve(targetDir),
    CARGO_BUILD_JOBS: env.CARGO_BUILD_JOBS ?? '4',
  };
}

/** Compiles a frozen snapshot's binary for the host desktop target (`--bin` or default bin). */
export async function compileNativeCandidate({
  game,
  snapshotDir,
  targetDir,
  binName = null,
  profile = 'dev',
  env = process.env,
}) {
  mkdirSync(targetDir, { recursive: true });
  const t0 = performance.now();
  const args = [
    'cargo',
    'build',
    '--manifest-path',
    join(snapshotDir, 'Cargo.toml'),
    ...(existsSync(join(snapshotDir, 'Cargo.lock')) ? ['--locked'] : []),
    ...(profile === 'release' ? ['--release'] : []),
    ...(binName ? ['--bin', binName] : []),
  ];
  const child = Bun.spawn(args, {
    cwd: snapshotDir,
    stdout: 'pipe',
    stderr: 'pipe',
    env: snapshotCargoEnv(game, { targetDir, env }),
  });
  const [stdout, stderr, code] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ]);
  const compileMs = Math.round((performance.now() - t0) * 100) / 100;
  const exe = process.platform === 'win32' ? `${binName ?? game.name}.exe` : (binName ?? game.name);
  const artifactPath = join(targetDir, profile === 'release' ? 'release' : 'debug', exe);
  if (code !== 0 || !existsSync(artifactPath)) {
    return { ok: false, code, compileMs, stdout, stderr, artifactPath: null };
  }
  return { ok: true, code: 0, compileMs, stdout, stderr, artifactPath };
}

/** Compiles a frozen snapshot's `cdylib` for `wasm32-unknown-unknown` (development web target). */
export async function compileWasmCandidate({
  game,
  snapshotDir,
  targetDir,
  profile = 'dev',
  env = process.env,
}) {
  mkdirSync(targetDir, { recursive: true });
  const t0 = performance.now();
  const args = [
    'cargo',
    'build',
    '--manifest-path',
    join(snapshotDir, 'Cargo.toml'),
    '--target',
    'wasm32-unknown-unknown',
    '--lib',
    ...(existsSync(join(snapshotDir, 'Cargo.lock')) ? ['--locked'] : []),
    ...(profile === 'release' ? ['--release'] : []),
  ];
  const child = Bun.spawn(args, {
    cwd: snapshotDir,
    stdout: 'pipe',
    stderr: 'pipe',
    env: snapshotCargoEnv(game, { targetDir, env }),
  });
  const [stdout, stderr, code] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ]);
  const compileMs = Math.round((performance.now() - t0) * 100) / 100;
  const stem = game.name.replace(/-/g, '_');
  const artifactPath = join(
    targetDir,
    'wasm32-unknown-unknown',
    profile === 'release' ? 'release' : 'debug',
    `${stem}.wasm`,
  );
  if (code !== 0 || !existsSync(artifactPath)) {
    return { ok: false, code, compileMs, stdout, stderr, artifactPath: null };
  }
  return { ok: true, code: 0, compileMs, stdout, stderr, artifactPath };
}

/**
 * Generates the ES module `schema.mjs` text for a frozen snapshot by running its
 * `--example schema` binary against the keyed native target directory.
 */
export async function generateSchemaSource({
  game,
  snapshotDir,
  targetDir,
  env = process.env,
}) {
  mkdirSync(targetDir, { recursive: true });
  const t0 = performance.now();
  const args = [
    'cargo',
    'run',
    '--manifest-path',
    join(snapshotDir, 'Cargo.toml'),
    '--example',
    'schema',
    '--quiet',
    ...(existsSync(join(snapshotDir, 'Cargo.lock')) ? ['--locked'] : []),
  ];
  const child = Bun.spawn(args, {
    cwd: snapshotDir,
    stdout: 'pipe',
    stderr: 'pipe',
    env: snapshotCargoEnv(game, { targetDir, env }),
  });
  const [stdout, stderr, code] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ]);
  const schemaMs = Math.round((performance.now() - t0) * 100) / 100;
  if (code !== 0 || !stdout.trim()) {
    return { ok: false, code, schemaMs, stdout, stderr, schemaSource: null };
  }
  return { ok: true, code: 0, schemaMs, stdout, stderr, schemaSource: stdout };
}
