// Scratch games and a scratch engine for the checks of `game new` and of the engine line
// (LLP 1183.009 §5, laws 1 and 2). Each is made under the system's temporary directory, one
// directory a run, and removed after: a check writes nothing in the tree it is run from.
import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { engineState } from '../line.mjs';
import { scaffold } from '../new.mjs';

/** The engine checkout these checks are run from. */
export const ENGINE = resolve(import.meta.dir, '../../..');

/** A directory of this run's own, with the call that removes it. */
export function scratch(label) {
  const dir = mkdtempSync(join(realpathSync(tmpdir()), `exact-game-${label}-`));
  scratches.push(dir);
  return { dir, remove: () => rmSync(dir, { recursive: true, force: true }) };
}
const scratches = [];

/** A Cargo home that holds no configuration, for a check of the engine line: what this host's
 * own Cargo home configures is the host's, and a check reads it only where it says so. */
export const unconfigured = join(realpathSync(tmpdir()), 'exact-game-no-cargo-home'), apart = { home: unconfigured };

/** The same for a game on a scratch engine, which holds no crate for Cargo to resolve. */
export const scratched = { ...apart, resolved: () => [] };

/** Git's answer in `at`, refusing a failure. */
export function git(at, ...args) {
  const child = Bun.spawnSync(['git', '-C', at, '-c', 'user.name=fixture', '-c', 'user.email=fixture.invalid', ...args], { stdout: 'pipe', stderr: 'pipe' });
  assert.equal(child.exitCode, 0, `git ${args.join(' ')}: ${child.stderr.toString()}`);
  return child.stdout.toString();
}

/** How the checks of a copy read the engine they are run from: as Git has it, or, in a working
 * tree whose inputs are being edited, where no commit names the tree, as the commit beneath the
 * edits. The reading of a checkout by Git is itself checked on a scratch engine. */
export function stateOf(engine = ENGINE) {
  const { commit, changed } = engineState(engine);
  return changed.length ? () => ({ commit, changed: [] }) : engineState;
}

/** The files Git knows under `dir` of `engine`, ignored files left out. */
export const filesOf = (engine, dir) => git(engine, 'ls-files', '--cached', '--others', '--exclude-standard', '-z', '--', dir).split('\0').filter(Boolean);

/** A small engine checkout with a Git of its own, committed: the starters, the workspace's
 * manifest and lock, the toolchain file, the JavaScript manifests, the tool, the proof's
 * script, the guide and one file under `gpu/`. No crate of the engine is in it, so nothing
 * builds against it. */
export function scratchEngine(root) {
  // Made once in the run's own scratch directory and copied for each case: every copy is a
  // checkout of its own, at one commit, and the first goes when its directory does.
  const engine = join(root, 'checkout'), within = scratches.find(dir => root.startsWith(`${dir}/`)), template = within ? join(within, 'engine-made-once') : engine;
  if (!existsSync(template)) {
    for (const file of ['game/Cargo.toml', 'game/Cargo.lock', 'rust-toolchain.toml', 'package.json', 'bun.lock', 'game/GUIDE.md', 'game/web/bun-pin.mjs', 'game/dev/game.mjs', 'game/dev/tool.mjs', 'game/dev/inspect.mjs', 'game/dev/ship.mjs', 'game/dev/line.mjs', 'game/dev/new.mjs', 'game/scripts/architectures', 'game/scripts/artifact.mjs', ...filesOf(ENGINE, 'game/starter')]) {
      mkdirSync(dirname(join(template, file)), { recursive: true });
      cpSync(join(ENGINE, file), join(template, file));
    }
    mkdirSync(join(template, 'gpu'));
    writeFileSync(join(template, 'gpu/input.txt'), 'an input of a build\n');
    writeFileSync(join(template, 'notes.txt'), 'no input of a build\n');
    git(template, 'init', '--quiet');
    git(template, 'add', '-A');
    git(template, 'commit', '--quiet', '-m', 'engine');
  }
  if (template !== engine) {
    mkdirSync(root, { recursive: true });
    cpSync(template, engine, { recursive: true });
  }
  return engine;
}

/** A lock for a game with no Cargo run: the engine's own lock, whose versions are the engine's. */
export const copiedLock = (dir, engine) => cpSync(join(engine, 'game/Cargo.lock'), join(dir, 'Cargo.lock'));

/** A directory under `parent` that this call made, so never one that was there, with the call
 * that removes it and nothing else. Its name can name a crate. */
export function ownDirectory(parent) {
  for (;;) {
    const dir = join(parent, `member-copy-${randomBytes(4).toString('hex')}`);
    try { mkdirSync(dir); } catch (error) { if (error.code === 'EEXIST') continue; throw error; }
    return { dir, remove: () => rmSync(dir, { recursive: true, force: true }) };
  }
}

/** A member copy of a starter in `engine`'s workspace, for the length of `body`: it is made in a
 * directory of this call's own, and after it the members list and the workspace's lock are put
 * back and that directory alone is removed. */
export async function withMember(engine, kind, body, own = ownDirectory) {
  const kept = ['game/Cargo.toml', 'game/Cargo.lock'].map(file => [join(engine, file), readFileSync(join(engine, file))]), place = own(join(engine, 'game'));
  try { return await body(scaffold({ engine, dir: place.dir, kind, member: true }), place.dir); } finally {
    place.remove();
    for (const [file, bytes] of kept) writeFileSync(file, bytes);
  }
}
