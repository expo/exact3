// `game new <dir> [--starter <kind>] [--member]` (LLP 1183.009 O1, O2): a new game is a copy of
// a starter, a game the engine checks under `game/starter/<kind>`. The copy rewrites one list,
// in the files that list names, and nothing else; every other file is the starter's byte for
// byte. The list: the crate's name wherever it appears, the page's name and title, the
// identity's logic number, and, for a game that is a workspace of its own, the manifest's
// dependency lines with the workspace table, the profiles and the engine line it gains, beside
// a lock seeded from the engine's, the engine's toolchain file and the `engine` link.
import { chmodSync, copyFileSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, readlinkSync, realpathSync, renameSync, rmSync, statSync, symlinkSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { createRequire } from 'node:module';
import { basename, dirname, isAbsolute, join, posix, relative, resolve, sep } from 'node:path';
import { isDeepStrictEqual } from 'node:util';
import { cargoEnv, checkCargo, engineState, holds, readGame, Refusal, resolvedPackages, sourced } from './line.mjs';

/** The identity's logic number for a game's name: nonzero, the first eight bytes of the name's
 * SHA-256, written as the literal a game's source holds. */
export function logicOf(name) {
  const digits = createHash('sha256').update(`exact-game ${name}`).digest('hex').slice(0, 16);
  return `0x${(/^0+$/.test(digits) ? '0000000000000001' : digits).match(/.{4}/g).join('_')}`;
}

/** A page's title for a game's name: its words, each begun with a capital. */
export const titleOf = name => name.split('-').map(word => word[0].toUpperCase() + word.slice(1)).join(' ');

// Names Cargo or Rust keeps: the standard crates, the test crate, the names of Cargo's build
// directories, which no program may have, and the language's keywords. A contextual keyword
// (`union`, `auto`, `default`, `raw`, `safe`) names a crate as any other word does.
const RESERVED = 'test core std alloc proc-macro build deps examples incremental abstract as async await become box break const continue crate do dyn else enum extern false final fn for gen if impl in let loop macro match mod move mut override priv pub ref return self static struct super trait true try type typeof unsafe unsized use virtual where while yield'.split(' ');
const value = v => typeof v === 'string' ? JSON.stringify(v) : String(v);
// A page's description, read as the page build reads it and at once.
const described = createRequire(import.meta.url);

/** One starter's files and what `new` rewrites in them. */
function starterOf(engine, kind) {
  const dir = join(engine, 'game/starter', kind);
  const kinds = existsSync(dirname(dir)) ? readdirSync(dirname(dir)).filter(name => existsSync(join(dirname(dir), name, 'Cargo.toml'))).sort() : [];
  if (!kinds.includes(kind)) throw new Refusal(`the engine has no starter ${JSON.stringify(kind)}`, `name one of ${kinds.join(', ') || 'none'} with --starter`);
  const listed = Bun.spawnSync(['git', '-C', dir, 'ls-files', '--cached', '--others', '--exclude-standard', '-z', '--', '.'], { stdout: 'pipe', stderr: 'pipe' });
  if (listed.exitCode !== 0) throw new Refusal(`the starter's files could not be listed (${listed.stderr.toString().trim()})`, 'run the tool from an engine checkout');
  const page = readFileSync(join(dir, 'page.mjs'), 'utf8'), field = name => page.match(new RegExp(`^  ${name}: '([^']+)',$`, 'm'))?.[1], html = described(join(dir, 'page.mjs')).default?.html;
  // The files the list names (O1): the manifest, the Rust sources, the page's description and its HTML. Every other is copied byte for byte.
  const rewritten = file => ['Cargo.toml', 'page.mjs', html].includes(file) || file.endsWith('.rs');
  const starter = { dir, rewritten, files: listed.stdout.toString().split('\0').filter(file => file && existsSync(join(dir, file))).sort(), package: Bun.TOML.parse(readFileSync(join(dir, 'Cargo.toml'), 'utf8')).package.name, name: field('name'), title: field('title') };
  if (!starter.name || !starter.title) throw new Refusal(`${join(dir, 'page.mjs')} does not state its name and title each on a line of its own`, "write name: '…', and title: '…', as the first fields of the description");
  return starter;
}

/** Writes each table of `tables` under `[prefix.<name>]`, its scalars first and its tables after. */
function tablesText(prefix, tables) {
  let text = '';
  for (const [name, table] of Object.entries(tables)) {
    const scalars = Object.entries(table).filter(([, v]) => typeof v !== 'object'), nested = Object.entries(table).filter(([, v]) => typeof v === 'object' && !Array.isArray(v));
    if (scalars.length + nested.length !== Object.keys(table).length) throw new Refusal(`the engine's [${prefix}.${name}] holds a value this tool does not write`, 'write the table into the game\'s Cargo.toml by hand');
    text += `\n[${prefix}.${name}]\n${scalars.map(([key, v]) => `${key} = ${value(v)}\n`).join('')}${tablesText(`${prefix}.${name}`, Object.fromEntries(nested))}`;
  }
  return text;
}

/** What a game that is its own workspace gains in its manifest: the engine line, the workspace
 * table with the package fields its crate inherits, and the engine's profiles (O2). */
export function gained(workspace, commit) {
  const fields = Object.entries(workspace.workspace?.package ?? {}).map(([key, v]) => `${key} = ${value(v)}\n`).join('');
  return `
# The engine this game builds against, through the \`engine\` link beside this file.
[package.metadata.exact-game]
engine = "${commit}"

# A workspace of its own: its own lock and target directory. Nothing under the link is a member.
[workspace]
exclude = ["engine"]
resolver = "2"

[workspace.package]
${fields}
# The engine's profiles, which every command holds equal to the engine's.${tablesText('profile', workspace.profile ?? {})}`;
}

/** A starter's manifest for a game that is its own workspace: each dependency the engine's
 * workspace gives by name is written as that workspace states it, a path through the link. */
export function ownManifest(text, workspace, commit) {
  const through = spec => typeof spec === 'string' ? value(spec) : `{ ${Object.entries(spec).map(([key, v]) => `${key} = ${key === 'path' ? value(posix.join('engine/game', v)) : Array.isArray(v) ? `[${v.map(value).join(', ')}]` : value(v)}`).join(', ')} }`;
  let table = '';
  const lines = text.trimEnd().split('\n').map(line => {
    table = line.match(/^\[(.+)\]$/)?.[1] ?? table;
    const found = /dependencies$/.test(table) && line.match(/^([\w-]+)(?:\.workspace = true| = \{ workspace = true \})$/);
    if (!found) return line;
    const spec = workspace.workspace?.dependencies?.[found[1]];
    if (spec === undefined) throw new Refusal(`the starter depends on ${found[1]}, which the engine's workspace does not name`, 'name it under [workspace.dependencies] in game/Cargo.toml');
    return `${found[1]} = ${through(spec)}`;
  });
  return `${lines.join('\n')}\n${gained(workspace, commit)}`;
}

/** Each table under `tables` that states a value, by its dotted name under `prefix`. */
function* stated(prefix, tables) {
  for (const [name, table] of Object.entries(tables)) {
    const scalars = Object.entries(table).filter(([, v]) => typeof v !== 'object');
    if (scalars.length) yield [`${prefix}.${name}`, Object.fromEntries(scalars)];
    yield* stated(`${prefix}.${name}`, Object.fromEntries(Object.entries(table).filter(([, v]) => typeof v === 'object' && !Array.isArray(v))));
  }
}

/** A game's manifest moved to another engine commit (`game engine <commit>`): the engine line,
 * `[workspace.package]` and the profiles become what `gained` states, each key on its own line,
 * and every other byte is kept. A manifest whose engine tables are written another way, so that
 * a rewrite of lines would change something else or leave one of them, is refused. */
export function movedManifest(text, workspace, commit) {
  const target = Bun.TOML.parse(gained(workspace, commit)), line = 'package.metadata.exact-game';
  const wanted = new Map([[line, { engine: commit }], ['workspace.package', target.workspace.package], ...stated('profile', target.profile ?? {})]);
  const ours = name => wanted.has(name) || name === 'profile' || name.startsWith('profile.');
  const sections = [['', []]];
  for (const row of text.split('\n')) {
    const name = row.match(/^\s*\[\s*([^[\]]+?)\s*\]\s*(?:#.*)?$/)?.[1].replace(/\s*\.\s*/g, '.');
    if (name !== undefined || /^\s*\[\[/.test(row)) sections.push([name ?? '', [row]]); else sections.at(-1)[1].push(row);
  }
  const same = (row, key, v) => { try { return JSON.stringify(Bun.TOML.parse(row)[key]) === JSON.stringify(v); } catch { return false; } };
  const rows = sections.flatMap(([name, body]) => {
    if (!ours(name)) return body;
    // A profile the engine no longer states loses its header and its keys; of the line's own table the engine owns one key.
    const left = new Map(Object.entries(wanted.get(name) ?? {})), out = wanted.has(name) ? [body[0]] : [];
    wanted.delete(name);
    let after = out.length;
    for (const row of body.slice(1)) {
      const key = row.match(/^\s*([\w-]+)\s*=/)?.[1];
      if (key === undefined || (name === line && !left.has(key))) out.push(row);
      else if (left.has(key)) out.push(same(row, key, left.get(key)) ? row : `${key} = ${value(left.get(key))}`);
      if (key !== undefined && left.delete(key)) after = out.length;
    }
    out.splice(after, 0, ...[...left].map(([key, v]) => `${key} = ${value(v)}`));
    return out;
  });
  // A table the engine states and the game lacks goes after everything, before the file's last line end.
  const missing = [...wanted].flatMap(([name, table]) => ['', `[${name}]`, ...Object.entries(table).map(([key, v]) => `${key} = ${value(v)}`)]);
  rows.splice(rows.at(-1) === '' ? -1 : rows.length, 0, ...missing);
  const moved = rows.join('\n'), expected = Bun.TOML.parse(text);
  (((expected.package ??= {}).metadata ??= {})['exact-game'] ??= {}).engine = commit;
  (expected.workspace ??= {}).package = target.workspace.package;
  if (target.profile) expected.profile = target.profile; else delete expected.profile;
  let parsed;
  try { parsed = Bun.TOML.parse(moved); } catch { parsed = null; }
  if (!isDeepStrictEqual(parsed, expected)) throw new Refusal('Cargo.toml\'s engine tables are not each a table of its own with a key a line, so this tool cannot rewrite them and keep the rest', `write [${line}], [workspace.package] and each [profile.…] so, or set them by hand to the engine's: ${gained(workspace, commit).split('\n').filter(row => row && !row.startsWith('#')).join('; ')}`);
  return moved;
}

/** Seeds a game's lock from the engine's: Cargo keeps every version the engine's lock names
 * and drops the packages the game does not reach. Returns what Cargo resolved (`sourced`). */
export function seedLock(dir, engine, env = process.env) {
  copyFileSync(join(engine, 'game/Cargo.lock'), join(dir, 'Cargo.lock'));
  const child = Bun.spawnSync(['cargo', 'metadata', '--format-version', '1', '--manifest-path', join(dir, 'Cargo.toml')], { cwd: dir, stdout: 'pipe', stderr: 'pipe', env: cargoEnv({ own: true, dir }, [], env) });
  if (child.exitCode !== 0) throw new Refusal(`Cargo did not resolve the game against its engine:\n${child.stderr.toString().trim()}`, 'read Cargo\'s message; the game\'s dependencies are paths through its engine link');
  return JSON.parse(child.stdout.toString()).packages.map(p => ({ name: p.name, source: p.source, manifest: p.manifest_path }));
}

/** Makes the game. `engine` is the checkout this tool is in; `state` reads it as Git has it,
 * `lock` seeds the copy's lock and gives what Cargo resolved, or `resolved` does, and `env` and
 * `home` are what Cargo would read (`holds`).
 * Returns the game's name and what was written, file by file. */
export function scaffold({ engine, dir, kind = '2d', member = false, state = engineState, lock = seedLock, resolved = resolvedPackages, env = process.env, home }) {
  dir = resolve(dir);
  const name = basename(dir), crate = name.replaceAll('-', '_'), starter = starterOf(engine, kind);
  if (!/^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/.test(name)) throw new Refusal(`${JSON.stringify(name)} cannot name a game's crate`, 'name the directory in lowercase letters, digits and single hyphens, beginning with a letter (skiff, night-heron)');
  if (RESERVED.includes(name)) throw new Refusal(`${name} is a name Rust or Cargo keeps, so no game's crate can have it`, 'choose another name for the game');
  const workspace = Bun.TOML.parse(readFileSync(join(engine, 'game/Cargo.toml'), 'utf8'));
  if (Bun.TOML.parse(readFileSync(join(engine, 'game/Cargo.lock'), 'utf8')).package.some(p => p.name === name)) throw new Refusal(`${name} is a crate the engine's lock names`, 'choose another name for the game');
  if (existsSync(dir) && (!statSync(dir).isDirectory() || readdirSync(dir).length)) throw new Refusal(`${dir} exists and is not an empty directory`, 'name a directory that does not exist yet');
  const inEngine = (to => !!to && to !== '..' && !to.startsWith(`..${sep}`) && !isAbsolute(to))(relative(join(engine, 'game'), dir));
  if (member && !inEngine) throw new Refusal(`a member is a directory under ${join(engine, 'game')}, and ${dir} is not`, 'name one there, or leave --member out for a game that is its own workspace');
  // A member's page joins the engine's page table, where one name selects one page.
  const taken = member && (workspace.workspace?.members ?? []).find(other => existsSync(join(engine, 'game', other, 'page.mjs')) && described(join(engine, 'game', other, 'page.mjs')).default?.name === name);
  if (taken) throw new Refusal(`${name} is the name of the page of game/${taken}, and one name selects one page`, 'choose another name for the game');
  if (!member && inEngine) throw new Refusal(`${dir} is inside the engine's workspace`, 'pass --member, or name a directory outside the engine checkout');
  const { commit, changed } = member ? { changed: [] } : state(engine);
  if (changed.length) throw new Refusal(`${changed.length} of the engine's build inputs differ from its commit (${changed.slice(0, 3).join(', ')}${changed.length > 3 ? ', …' : ''}), so no commit names this engine`, 'commit them, or make a member of this checkout with --member');
  if (!member) checkCargo(dir, env, home);
  const title = titleOf(name), logic = logicOf(name), wrote = [];
  const rewrite = (file, text) => {
    text = text.replaceAll(starter.package, name).replaceAll(starter.package.replaceAll('-', '_'), crate).replaceAll(starter.title, title);
    if (file === 'page.mjs') text = text.replace(`  name: '${starter.name}',`, `  name: '${name}',`);
    if (file === 'src/lib.rs') {
      const literal = /^(\s*logic: )0x[0-9a-f_]+,$/m;
      if (text.match(new RegExp(literal, 'gm'))?.length !== 1) throw new Refusal('the starter\'s src/lib.rs does not state its identity\'s logic number once', 'write `logic: 0x…,` on a line of its own in its Identity');
      text = text.replace(literal, `$1${logic},`);
    }
    return file === 'Cargo.toml' && !member ? ownManifest(text, workspace, commit) : text;
  };
  // Every file is made before any is written: a refusal leaves nothing behind.
  const texts = starter.files.map(file => [file, starter.rewritten(file) ? rewrite(file, readFileSync(join(starter.dir, file), 'utf8')) : readFileSync(join(starter.dir, file))]);
  const fresh = !existsSync(dir);
  try {
    for (const [file, text] of texts) {
      const to = join(dir, file);
      mkdirSync(dirname(to), { recursive: true });
      writeFileSync(to, text);
      chmodSync(to, statSync(join(starter.dir, file)).mode & 0o777);
      wrote.push(file);
    }
    if (member) {
      const root = join(engine, 'game/Cargo.toml'), text = readFileSync(root, 'utf8'), listed = text.match(/^members = \[(.*)\]$/m);
      if (!listed) throw new Refusal(`${root} does not list its members on one line`, 'write members = [...] on one line');
      writeFileSync(root, text.replace(listed[0], `members = [${listed[1]}, ${JSON.stringify(relative(join(engine, 'game'), dir).split(sep).join('/'))}]`));
      return { name, dir, wrote, member: relative(engine, root) };
    }
    copyFileSync(join(engine, 'rust-toolchain.toml'), join(dir, 'rust-toolchain.toml'));
    symlinkSync(engine, join(dir, 'engine'), 'dir');
    const seeded = lock(dir, engine, env), game = readGame(dir);
    wrote.push('Cargo.lock', 'rust-toolchain.toml', 'engine');
    holds(game, state, { env, home });
    sourced(game, seeded ?? resolved(game, env));
  } catch (error) {
    if (fresh) rmSync(dir, { recursive: true, force: true }); else for (const entry of readdirSync(dir)) rmSync(join(dir, entry), { recursive: true, force: true });
    throw error;
  }
  return { name, dir, wrote: wrote.sort(), commit };
}

/** `game engine --at <path>`: points the game at an engine checkout, seeding a lock where it has
 * none. The checkout is read first, by its canonical path, and the link is replaced only where
 * the line holds there; a refusal leaves the link, and the absence of a lock, as they were.
 * Returns the path the link names. */
export function relink(game, path, { cwd = process.cwd(), state = engineState, lock = seedLock, env = process.env, home } = {}) {
  if (!game.own) throw new Refusal(`${game.dir} is a member of the engine's workspace, so its engine is its checkout`, 'nothing: a member has no link');
  const named = resolve(cwd, path), link = join(game.dir, 'engine'), file = join(game.dir, 'Cargo.lock');
  if (!existsSync(named)) throw new Refusal(`${named} is not there`, 'name the root of an engine checkout');
  const to = realpathSync(named), was = lstatSync(link, { throwIfNoEntry: false });
  if (!existsSync(join(to, 'game/Cargo.toml')) || !existsSync(join(to, 'game/dev/game.mjs'))) throw new Refusal(`${to} is no engine checkout (it holds no game/Cargo.toml and game/dev/game.mjs)`, 'name the root of an engine checkout');
  if (was && !was.isSymbolicLink()) throw new Refusal(`${link} is a ${was.isDirectory() ? 'directory' : 'file'} and no link, and this tool replaces only a link`, 'move it away, then run this again');
  holds({ ...game, engine: to, at: to }, state, { env, home });
  // A link is replaced whole: one made beside it, under a name nothing there has, takes its name.
  const point = target => {
    for (let n = 0; ; n += 1) {
      const next = `${link}.next-${process.pid}-${n}`;
      try { symlinkSync(target, next, 'dir'); } catch (error) { if (error.code === 'EEXIST' && n < 64) continue; throw error; }
      try { return renameSync(next, link); } catch (error) { rmSync(next, { force: true }); throw error; }
    }
  };
  const before = was ? readlinkSync(link) : null, seeded = !existsSync(file);
  try {
    point(to);
    if (seeded) lock(game.dir, to, env);
    holds(readGame(game.dir), state, { env, home });
  } catch (error) {
    if (seeded) rmSync(file, { force: true });
    if (before === null) rmSync(link, { force: true }); else point(before);
    throw error;
  }
  return to;
}
