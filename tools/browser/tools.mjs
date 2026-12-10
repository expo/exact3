import { spawnSync } from "node:child_process";

import { createHash } from "node:crypto";

import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";

import { homedir } from "node:os";

import { dirname, resolve } from "node:path";

import { fileURLToPath } from "node:url";

import { cargoOnPath } from "./cargo-check.mjs";

import { digest, lockClosure, seen, workspaceManifest } from "./kept.mjs";

import { within } from "./paths.mjs";

export const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../..');

/** `env` for a tool run for this checkout: `EXACT_ROOT` names it, over any the caller inherited. */
export const toolEnv = (env = process.env) => ({ ...env, EXACT_ROOT: ROOT });

/** A tool to run: its command and leading arguments, the environment to run it in, and `done()`, for when it ends. */
export const launch = (cmd, pre = [], done = () => {}, env = process.env) => ({ cmd, pre, env: toolEnv(env), done });

/** The packages whose source roots the static web build reads. */
export const WEB_CRATES = ['exact-static-web', 'exact-web-motion', 'exact-textflow'];

const TRIPLES = { 'darwin-arm64': 'aarch64-apple-darwin', 'darwin-x64': 'x86_64-apple-darwin', 'linux-x64': 'x86_64-unknown-linux-gnu', 'linux-arm64': 'aarch64-unknown-linux-gnu' };

/** This machine's target triple, as Rust names it, without asking rustc. */
export const hostTriple = () => TRIPLES[`${process.platform}-${process.arch}`] ?? `${process.arch}-${process.platform}`;

const sha = (bytes) => createHash('sha256').update(bytes).digest('hex');

const home = (env) => env.HOME ?? homedir();

const cacheDir = (env = process.env) => resolve(home(env), '.cache/exact/tools', hostTriple());

const pin = () => Bun.TOML.parse(readFileSync(resolve(ROOT, 'rust-toolchain.toml'), 'utf8')).toolchain.channel;

const short = (commit) => commit?.slice(0, 12) ?? 'an unknown commit';

/** Whether this machine cannot build exact2's Rust: no `cargo`, or not the pinned toolchain (D5). */
export function rustMissing(env = process.env) {
  if (!cargoOnPath({ ...env }, home(env))) return true;
  return !existsSync(resolve(env.RUSTUP_HOME ?? resolve(home(env), '.rustup'), 'toolchains', `${pin()}-${hostTriple()}`));
}

/** Whether a fetched set may run here: only where Rust is missing, or where `EXACT_TOOLS_ORIGIN` names an origin;
 * never under `none` (D5). */
export function fetchedAllowed(env = process.env) {
  const origin = env.EXACT_TOOLS_ORIGIN;
  return origin !== 'none' && (!!origin || rustMissing(env));
}

/** The sets in this machine's cache, newest first, each `{ dir, manifest }`. */
function sets(env = process.env) {
  const dir = cacheDir(env);
  let names;
  try { names = readdirSync(dir).filter(n => !n.includes('.')); } catch { return []; }
  return names.flatMap(name => {
    try { return [{ dir: resolve(dir, name), manifest: JSON.parse(readFileSync(resolve(dir, name, 'manifest.json'), 'utf8')) }]; } catch { return []; }
  }).sort((a, b) => (b.manifest.built ?? 0) - (a.manifest.built ?? 0));
}

/** Where product `name` of a set differs from this checkout: the first input whose bytes are not its own, or the
 * closure or workspace manifest; null when it matches. */
function differs(product) {
  for (const [file, bytes] of product.inputs) if (digest(resolve(ROOT, file)) !== bytes) return file;
  try {
    if (JSON.stringify(lockClosure(ROOT, product.crate)) !== JSON.stringify(product.closure)) return `Cargo.lock (${product.crate}'s closure)`;
    if (sha(JSON.stringify(workspaceManifest(ROOT))) !== product.workspace) return 'Cargo.toml (the workspace manifest)';
  } catch (error) { return error.message; }
  return null;
}

/** What a checkout saw of a matched product's inputs; while it is unchanged the product is not hashed again (D3). */
const glance = (entry, product) => sha(JSON.stringify([entry, product.inputs.map(([file]) => seen(resolve(ROOT, file))), seen(resolve(ROOT, 'Cargo.lock')), seen(resolve(ROOT, 'Cargo.toml'))]));

const stampOf = (name) => resolve(ROOT, 'target/tools', `${name}.json`);

/**
 * Product `name` from the newest set in this machine's cache that `source` made (`built` here by `keep`, or
 * `fetched`) and whose inputs are this checkout's bytes: `{ path, set, product }`, or null.
 */
export function fromSet(name, source, env = process.env) {
  try {
    const last = JSON.parse(readFileSync(stampOf(name), 'utf8'));
    const set = { dir: last.entry, manifest: JSON.parse(readFileSync(resolve(last.entry, 'manifest.json'), 'utf8')) };
    const product = set.manifest.products[name];
    if (within(cacheDir(env), set.dir) && set.manifest.source === source && glance(last.entry, product) === last.glance && existsSync(resolve(set.dir, product.file)))
      return { path: resolve(set.dir, product.file), set, product };
  } catch {}
  for (const set of sets(env)) {
    const product = set.manifest.products?.[name];
    if (set.manifest.source !== source || !product || differs(product)) continue;
    try {
      mkdirSync(dirname(stampOf(name)), { recursive: true });
      writeFileSync(stampOf(name), JSON.stringify({ entry: set.dir, glance: glance(set.dir, product) }));
    } catch {}
    return { path: resolve(set.dir, product.file), set, product };
  }
  return null;
}

/** The set D5's order takes product `name` from, after this checkout's own fresh build: one built here, else (where a
 * kept product does not answer first) a fetched one where that is allowed. */
export const fromSets = (name, env = process.env) => fromSet(name, 'built', env) ?? (fetchedAllowed(env) ? fromSet(name, 'fetched', env) : null);

/** Thrown where product `name` would need Cargo and Rust is missing: says why no set matched, the newest set's commit
 * (and how to check it out, when the tree is clean), then how to install Rust (D5). Its message is one
 * `error [rust-missing]: …` line, the form `contract build --json` keeps the id of. */
export class RustMissing extends Error {
  constructor(name, env = process.env) {
    const newest = sets(env).find(set => set.manifest.products?.[name]);
    let why = `no tool set on this machine has it (${cacheDir(env).replace(home(env), '~')})`, commit = '';
    if (newest) {
      const at = differs(newest.manifest.products[name]), built = short(newest.manifest.commit);
      why = at ? `${at} differs from the newest tool set's, built at ${built}` : `the tool set built at ${built} that matches was fetched, and EXACT_TOOLS_ORIGIN=none runs none`;
      // Its commit to check out, when that moves nothing of the author's and is not where the checkout is.
      const git = (...args) => spawnSync('git', ['-C', ROOT, ...args], { encoding: 'utf8' });
      const clean = git('status', '--porcelain', '--untracked-files=no');
      if (at && newest.manifest.commit && clean.status === 0 && clean.stdout === '' && git('rev-parse', 'HEAD').stdout.trim() !== newest.manifest.commit)
        commit = `; \`git -C ${ROOT} checkout ${newest.manifest.commit}\` brings this checkout to that set's sources`;
    }
    super(`error [rust-missing]: ${name} builds with Rust, which this machine does not have (cargo, with the pinned toolchain ${pin()}), and ${why}${commit}. Install Rust with rustup (https://rustup.rs), then run cargo build -p exact-static-web -p exact-filesystem`);
    this.rustMissing = true;
  }
  /** Says it on stderr, or, for `contract build --json`, as that reply's one diagnostic, at `file`. */
  say(json = false, file = '') {
    if (!json) console.error(this.message);
    else process.stdout.write(`${JSON.stringify([{ id: 'rust-missing', severity: 'error', message: this.message.replace(/^error \[rust-missing\]: /, ''), file, line: 0, col: 0, end_col: 0, related: [] }])}\n`);
  }
}

/** The Cargo metadata the set the web compiler is taken from recorded for `WEB_CRATES` (null when its inputs differ
 * here), in this checkout's paths: what the web build reads in place of asking Cargo (D5). */
export function setMetadata(set) {
  const recorded = set?.manifest.metadata;
  if (!recorded || recorded.inputs.some(([file, bytes]) => digest(resolve(ROOT, file)) !== bytes)) return null;
  const metadata = JSON.parse(JSON.stringify(recorded.record).replaceAll('<root>', JSON.stringify(ROOT).slice(1, -1)));
  return { ...metadata, workspace_root: ROOT, target_directory: resolve(ROOT, 'target') };
}
