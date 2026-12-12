// The engine line (LLP 1183.009 O2, O3): a game that is its own workspace names its engine
// once, `[package.metadata.exact-game] engine = "<commit>"`, and builds against the checkout its
// `engine` link leads to. `holds` is what every command checks first: the checkout is at that
// commit with every input of a build as committed, and the game's copy of the toolchain file,
// its profiles, its package fields and its lock are the engine's. Each refusal names its fix.
import { existsSync, readFileSync, realpathSync, statSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, isAbsolute, join, posix, relative, resolve, sep } from 'node:path';

/** The inputs of a build, from an engine checkout's root (including android/shell and root Cargo.toml). */
export const INPUTS = ['game', 'gpu', 'android/shell', 'Cargo.toml', 'rust-toolchain.toml', 'package.json', 'bun.lock'];

/** What the engine's own builds and a desktop write under those inputs, which no commit holds
 * and no build of a game reads: a directory or a file of one of these names wherever it is,
 * and what two fixtures make at these paths. Nothing else is left out of the commit check,
 * whatever rule ignores it: Cargo compiles a file whether or not Git lists it. */
export const OUTPUTS = { names: ['target', 'dist', 'dist-kept', 'node_modules', '.DS_Store'], paths: ['game/fixtures/look-rows/web/plain', 'game/fixtures/plant-life/assets'] };

/** A refusal with the command or the edit that fixes it. */
export class Refusal extends Error {
  constructor(what, fix) {
    super(`${what}; fix: ${fix}`);
    this.name = 'Refusal';
  }
}

/** What Git says of an engine checkout: its commit, and the inputs that differ from it, a file
 * an ignore rule hides among them. */
export function engineState(engine) {
  const git = (...args) => {
    const child = Bun.spawnSync(['git', '-C', engine, ...args], { stdout: 'pipe', stderr: 'pipe' });
    if (child.exitCode !== 0) throw new Refusal(`${engine} is not a Git checkout of an engine (${child.stderr.toString().trim().split('\n')[0]})`, 'point the game at one with ./game engine --at <an engine checkout>');
    return child.stdout.toString();
  };
  // A file no commit holds counts whether it is untracked or ignored, unless it is an output by name.
  const output = path => path.split('/').some(part => OUTPUTS.names.includes(part)) || OUTPUTS.paths.some(made => path === made || path.startsWith(`${made}/`));
  const changed = git('status', '--porcelain', '--untracked-files=all', '--ignored=matching', '--', ...INPUTS).split('\n').filter(Boolean)
    .filter(line => !(['??', '!!'].includes(line.slice(0, 2)) && output(line.slice(3)))).map(line => line.slice(3)).sort();
  return { commit: git('rev-parse', 'HEAD').trim(), changed };
}

const toml = file => Bun.TOML.parse(readFileSync(file, 'utf8'));
const within = (root, path) => { const to = relative(root, path); return !!to && to !== '..' && !to.startsWith(`..${sep}`) && !isAbsolute(to); };

/** A game's directory as its manifest states it: a workspace of its own with an engine line,
 * or a member of the engine workspace it is in, whose engine is its checkout. */
export function readGame(dir) {
  dir = existsSync(dir) ? realpathSync(dir) : resolve(dir);
  const file = join(dir, 'Cargo.toml');
  if (!existsSync(file)) throw new Refusal(`${dir} holds no Cargo.toml, so it is no game`, 'run this from a game\'s directory, or make one with game new <dir>');
  const manifest = toml(file), name = manifest.package?.name, line = manifest.package?.metadata?.['exact-game']?.engine;
  if (!name) throw new Refusal(`${file} names no package`, 'run this from a game\'s directory');
  if (manifest.workspace) {
    if (typeof line !== 'string' || !/^[0-9a-f]{40}$/.test(line)) throw new Refusal(`${file} is a workspace of its own and names no engine commit`, 'write [package.metadata.exact-game] engine = "<the engine checkout\'s commit, 40 hex digits>"');
    return { dir, file, manifest, name, line, own: true, engine: join(dir, 'engine') };
  }
  for (let at = dir; at !== resolve(at, '..'); at = resolve(at, '..')) {
    const root = join(at, 'game/Cargo.toml');
    if (!existsSync(root) || !within(join(at, 'game'), dir)) continue;
    const listed = (toml(root).workspace?.members ?? []).some(member => resolve(at, 'game', member) === dir);
    if (!listed) throw new Refusal(`${dir} is under ${join(at, 'game')} and is no member of its workspace`, `list ${relative(join(at, 'game'), dir)} in the members of ${root}`);
    return { dir, file, manifest, name, own: false, engine: at };
  }
  throw new Refusal(`${file} has no workspace of its own and is in no engine checkout`, 'make a game with game new <dir>, which writes its workspace table and its engine line');
}

/** The first leaf two tables differ at, as its dotted path and both values; undefined when equal. */
function firstDifference(ours, theirs, path = []) {
  const table = value => value !== null && typeof value === 'object' && !Array.isArray(value);
  if (!table(ours) || !table(theirs)) return JSON.stringify(ours) === JSON.stringify(theirs) ? undefined : { path, ours, theirs };
  for (const key of [...new Set([...Object.keys(theirs), ...Object.keys(ours)])]) {
    const found = firstDifference(ours[key], theirs[key], [...path, key]);
    if (found) return found;
  }
}
const written = value => value === undefined ? 'absent' : JSON.stringify(value);
const lockPackages = file => toml(file).package ?? [];

/** Refuses a game whose lock resolves a crate the engine's lock names to another version, or
 * holds the engine's version of one from another source or with another checksum. */
export function assertLock(gamePackages, enginePackages, lock = 'Cargo.lock') {
  const engine = new Map();
  for (const p of enginePackages) (engine.get(p.name) ?? engine.set(p.name, []).get(p.name)).push(p);
  for (const p of gamePackages) {
    const named = engine.get(p.name);
    if (!named || named.some(e => e.version === p.version && e.source === p.source && e.checksum === p.checksum)) continue;
    // The engine's version from elsewhere, or with other bytes: no update to that version changes the entry, so the lock is seeded again.
    if (named.some(e => e.version === p.version)) throw new Refusal(`${lock} holds ${p.name} ${p.version} from another source, or with another checksum, than the engine's lock`, 'rm Cargo.lock && ./game engine --at engine, which seeds the lock again from the engine\'s');
    const theirs = named.map(e => e.version).join(' or ');
    throw new Refusal(`${lock} resolves ${p.name} to ${p.version}, and the engine's lock names ${theirs}`, `cargo update -p ${p.name}@${p.version} --precise ${named.at(-1).version}`);
  }
}

/** What a command states for its Cargo itself, under every name Cargo reads it by: the game's
 * target directory, the compiler's flags, and the compiler, which the toolchain file names. */
const STATED = ['CARGO_TARGET_DIR', 'CARGO_BUILD_TARGET_DIR', 'CARGO_ENCODED_RUSTFLAGS', 'RUSTFLAGS', 'CARGO_BUILD_RUSTFLAGS', 'CARGO_ENCODED_RUSTDOCFLAGS', 'RUSTDOCFLAGS', 'CARGO_BUILD_RUSTDOCFLAGS', 'RUSTUP_TOOLCHAIN'];

/** The environment a command gives Cargo for `game`, made from `env`. For a game of its own it
 * holds the game's target directory, `flags` and no other flag (Cargo reads the encoded form
 * before `RUSTFLAGS` and before any `rustflags` a file configures), and no toolchain, so the
 * game's toolchain file names the compiler. A member builds as its workspace does. */
export function cargoEnv(game, flags = [], env = process.env) {
  if (!game.own) return { ...env };
  const kept = Object.fromEntries(Object.entries(env).filter(([name]) => !STATED.includes(name)));
  return { ...kept, CARGO_TARGET_DIR: join(game.dir, 'target'), CARGO_ENCODED_RUSTFLAGS: flags.join('\x1f'), CARGO_ENCODED_RUSTDOCFLAGS: '' };
}

/** Whether a variable changes what Cargo builds and is none a command states: a profile's
 * setting but its debug information, a build's or a target's but the job count, a compiler. */
const changes = name => !STATED.includes(name) && name !== 'CARGO_BUILD_JOBS' && (/^CARGO_(?:BUILD|TARGET|UNSTABLE)_|^RUSTC(?:$|_)/.test(name) || (/^CARGO_PROFILE_/.test(name) && !/^CARGO_PROFILE_\w+_DEBUG$/.test(name)));

/** The first key of a Cargo configuration that changes what is built and that no command
 * states over it; undefined where it holds none. */
function changing(stated) {
  for (const table of ['env', 'patch', 'paths', 'profile', 'unstable']) if (stated[table] !== undefined) return table;
  const key = Object.keys(stated.build ?? {}).find(key => !['jobs', 'rustflags', 'rustdocflags', 'target-dir'].includes(key));
  if (key) return `build.${key}`;
  for (const [target, table] of Object.entries(stated.target ?? {})) for (const key of Object.keys(table ?? {})) if (key !== 'rustflags') return `target.${target}.${key}`;
}

/** Refuses what would make Cargo build `game` otherwise than its line says and that a command
 * cannot set back (`cargoEnv`): a variable of the environment, or a key of a configuration
 * file in the game's directory, a directory above it or Cargo's home. */
function configured(game, env, home = env.CARGO_HOME ? resolve(game.dir, env.CARGO_HOME) : join(env.HOME ?? homedir(), '.cargo')) {
  const name = Object.keys(env).sort().find(changes);
  if (name) throw new Refusal(`the environment sets ${name}, which changes what Cargo builds for this game`, `unset ${name}`);
  const above = [];
  for (let at = game.dir; above.at(-1) !== join(at, '.cargo'); at = dirname(at)) above.push(join(at, '.cargo'));
  for (const dir of [...above, ...(above.includes(home) ? [] : [home])]) for (const file of [join(dir, 'config.toml'), join(dir, 'config')]) {
    if (!statSync(file, { throwIfNoEntry: false })?.isFile()) continue;
    let stated;
    try { stated = toml(file); } catch (error) { throw new Refusal(`${file} is not read as TOML (${String(error.message ?? error).split('\n')[0]}), so what it changes in a build is not known`, 'write it as Cargo reads it, or remove it'); }
    const key = changing(stated);
    if (key) throw new Refusal(`${file} states ${key}, which changes what Cargo builds for this game`, `remove ${key} from ${file}, or ${above.includes(dir) ? `move the game out from under ${dirname(dir)}` : 'give CARGO_HOME a directory whose configuration states none'}`);
  }
}

/** Refuses unless the engine line holds for `game` (what `readGame` gave). A member's engine is
 * its checkout, so nothing of a member is checked. `state` reads the checkout as Git has it,
 * `env` is the environment a command's Cargo would be made from, and `home` Cargo's home.
 * `game.at` is the path a fix names the checkout by where the link does not lead to it yet. */
export function holds(game, state = engineState, { env = process.env, home } = {}) {
  if (!game.own) return;
  const { dir, engine, line, manifest } = game, root = join(engine, 'game/Cargo.toml'), at = game.at ?? 'engine';
  if (!existsSync(root)) throw new Refusal(`${engine} leads to no engine checkout`, './game engine --at <an engine checkout>');
  configured(game, env, home);
  const { commit, changed } = state(engine);
  if (commit !== line) throw new Refusal(`the engine checkout is at ${commit}, and Cargo.toml names ${line}`, game.at ? `git -C ${at} checkout ${line}, then ./game engine --at ${at}` : `git -C engine checkout ${line}, or move the game to that commit with ./game engine ${commit}`);
  if (changed.length) throw new Refusal(`${changed.length} of the engine's build inputs differ from its commit (${changed.slice(0, 3).join(', ')}${changed.length > 3 ? ', …' : ''})`, `put them back with git -C ${at} restore --source HEAD --staged --worktree -- ${INPUTS.join(' ')} (an untracked file is removed by hand), or commit them there and run ./game engine <that commit>`);
  const toolchain = join(dir, 'rust-toolchain.toml'), theirs = join(engine, 'rust-toolchain.toml');
  if (!existsSync(toolchain) || readFileSync(toolchain, 'utf8') !== readFileSync(theirs, 'utf8')) throw new Refusal('rust-toolchain.toml is not the engine\'s, so a bare cargo here would use another compiler', `cp ${at}/rust-toolchain.toml rust-toolchain.toml`);
  const workspace = toml(root);
  for (const [table, ours, wanted] of [['profile', manifest.profile ?? {}, workspace.profile ?? {}], ['workspace.package', manifest.workspace.package ?? {}, workspace.workspace?.package ?? {}]]) {
    const found = firstDifference(ours, wanted);
    if (!found) continue;
    const key = found.path.at(-1), under = [table, ...found.path.slice(0, -1)].join('.');
    throw new Refusal(`Cargo.toml's ${under}.${key} is ${written(found.ours)}, and the engine's is ${written(found.theirs)}`, found.theirs === undefined ? `remove ${key} from [${under}] in Cargo.toml` : `write ${key} = ${written(found.theirs)} under [${under}] in Cargo.toml`);
  }
  // A field the crate states for itself is read as Cargo reads it: its own value, or the workspace's where it inherits.
  for (const [field, theirs] of Object.entries(workspace.workspace?.package ?? {})) {
    const stated = manifest.package?.[field], ours = stated?.workspace === true ? manifest.workspace.package?.[field] : stated;
    if (JSON.stringify(ours) !== JSON.stringify(theirs)) throw new Refusal(`Cargo.toml's package.${field} is ${written(ours)}, and the engine's is ${written(theirs)}`, `write ${field}.workspace = true under [package] in Cargo.toml`);
  }
  // A checkout a game is being pointed at has no link yet, and the lock is read once it has.
  if (game.at) return;
  const lock = join(dir, 'Cargo.lock');
  if (!existsSync(lock)) throw new Refusal('the game has no Cargo.lock, so its builds are held to nothing', './game engine --at engine, which seeds it from the engine\'s');
  assertLock(lockPackages(lock), lockPackages(join(engine, 'game/Cargo.lock')));
}

/** The packages Cargo resolves for a game of its own under its lock, each with the manifest it
 * would be built from. A lock that Cargo would change is refused. */
export function resolvedPackages(game, env = process.env) {
  const child = Bun.spawnSync(['cargo', 'metadata', '--format-version', '1', '--locked', '--manifest-path', game.file], { cwd: game.dir, stdout: 'pipe', stderr: 'pipe', env: cargoEnv(game, [], env) });
  if (child.exitCode !== 0) throw new Refusal(`Cargo does not resolve the game under its lock:\n${child.stderr.toString().trim()}`, 'where Cargo.toml gained a dependency, add it to the lock with cargo metadata --format-version 1 > /dev/null; otherwise read Cargo\'s message');
  return JSON.parse(child.stdout.toString()).packages.map(p => ({ name: p.name, source: p.source, manifest: p.manifest_path }));
}

/** Refuses unless each engine crate among `packages` (what Cargo resolves for `game`) is built
 * from the checkout the game's link names, by canonical path. A lock says nothing of where a
 * path package is, so the line holds the sources Cargo would compile only with this. */
export function sourced(game, packages) {
  if (!game.own) return;
  const checkout = realpathSync(game.engine), workspace = toml(join(game.engine, 'game/Cargo.toml')).workspace ?? {};
  const engine = new Set(lockPackages(join(game.engine, 'game/Cargo.lock')).filter(p => !p.source).map(p => p.name));
  for (const { name, source, manifest } of packages) {
    if (source !== null || !engine.has(name) || within(checkout, realpathSync(dirname(manifest)))) continue;
    const path = workspace.dependencies?.[name]?.path;
    throw new Refusal(`Cargo builds ${name} from ${realpathSync(dirname(manifest))}, which is outside the engine this game links (${checkout}), so its line says nothing of it`, `write ${name} = { path = "${path ? posix.join('engine/game', path) : 'engine/<its directory in the engine>'}" } in ${manifest.startsWith(join(game.dir, 'engine') + sep) || packages.every(p => p.source !== null || p.manifest === game.file || engine.has(p.name)) ? 'Cargo.toml' : 'the manifest that names it'}`);
  }
}

