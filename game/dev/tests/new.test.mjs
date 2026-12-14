// Law 1 of LLP 1183.009 §5: a scaffold is its starter. Two games made under two names differ
// from the starter and from each other only in O1's list: the crate's name where it appears,
// the page's name and title, the identity's logic number, and the manifest's dependency lines
// with the workspace table, the profiles, the engine line, the lock, the toolchain file and the
// link a game of its own gains. The list is stated here line by line, apart from the tool's
// rewrite, and each seed below is a copy the statement refuses.
//
// `GAME_COPIES=test` also runs `test` in each copy, which builds the engine once in the copy's
// own directory and takes minutes, so it runs hourly. What ships a copy is checked beside the
// starters (`game/starter/ship.test.mjs`), so that nothing here links the page build.
import { afterAll, describe, setDefaultTimeout, test } from 'bun:test';
import assert from 'node:assert/strict';
import { cpSync, existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { basename, join, posix, relative } from 'node:path';
import { BODIES, deliveries, main as command } from '../tool.mjs';
import { holds, readGame, Refusal, resolvedPackages, sourced } from '../line.mjs';
import { logicOf, scaffold as copy, titleOf } from '../new.mjs';
import { gamesOf, selectGame } from '../../web/pages.mjs';
import { apart, copiedLock, ENGINE, filesOf, git, ownDirectory, scratch, scratchEngine, stateOf, withMember } from './games.mjs';

setDefaultTimeout(60_000); // a watchdog for a hang, and no bound on work

// A copy is made and read with a Cargo home that configures nothing; a copy's own build, hourly, reads this host's.
const main = (argv, options = {}) => command(argv, { ...apart, ...options }), scaffold = options => copy({ ...apart, ...options });

const GAINED = ['Cargo.lock', 'engine', 'rust-toolchain.toml'];
/** The files of the 2D starter that O1's list names; every other is copied byte for byte. */
const REWRITTEN = ['Cargo.toml', 'examples/drive.rs', 'examples/schema.rs', 'page.mjs', 'src/lib.rs', 'src/main.rs', 'tests/game.rs', 'web/index.html'];
const read = (...path) => readFileSync(join(...path), 'utf8'), toml = (...path) => Bun.TOML.parse(read(...path));
const root = scratch('new'), state = stateOf(), STARTER = join(ENGINE, 'game/starter/2d');
afterAll(root.remove);

/** Every file under `dir`, a link named and not followed. */
function walk(dir, under = '') {
  return readdirSync(join(dir, under)).flatMap(name => {
    const at = join(under, name);
    return lstatSync(join(dir, at)).isDirectory() ? walk(dir, at) : [at.split('\\').join('/')];
  }).sort();
}

/** What a game's own files state of it. */
function stated(dir) {
  const page = read(dir, 'page.mjs'), field = name => page.match(new RegExp(`^  ${name}: '([^']+)',$`, 'm'))?.[1], pkg = toml(dir, 'Cargo.toml').package.name;
  return { dir, package: pkg, crate: pkg.replaceAll('-', '_'), page: field('name'), title: field('title'), logic: read(dir, 'src/lib.rs').match(/^\s*logic: (0x[0-9a-f_]+),$/m)?.[1] };
}

/** O1's list for one file: what a line of `a`'s may become in `b`'s, and nothing else. */
function listed(file, a, b) {
  const swaps = [];
  if (file === 'page.mjs') swaps.push([`  name: '${a.page}',`, `  name: '${b.page}',`], [`  package: '${a.package}',`, `  package: '${b.package}',`], [`  title: '${a.title}',`, `  title: '${b.title}',`]);
  if (/^(?:src\/main|examples\/\w+|tests\/\w+)\.rs$/.test(file)) swaps.push([`use ${a.crate}::`, `use ${b.crate}::`]);
  if (file === 'src/main.rs' || file === 'web/index.html') swaps.push([a.title, b.title]);
  if (file === 'src/lib.rs') swaps.push([`    logic: ${a.logic},`, `    logic: ${b.logic},`]);
  if (file === 'Cargo.toml') swaps.push([`name = "${a.package}"`, `name = "${b.package}"`]);
  return swaps;
}

/** The lines of `file` that differ between two games outside O1's list. `gains` lets a line of
 * a dependency table become its path through the link, and lets `b` hold lines after `a`'s. */
function outside(file, a, b, gains = false) {
  const ours = read(a.dir, file).trimEnd().split('\n'), theirs = read(b.dir, file).trimEnd().split('\n'), swaps = listed(file, a, b), found = [];
  if (gains ? theirs.length < ours.length : theirs.length !== ours.length) found.push(`${file} has ${theirs.length} lines in ${b.package} and ${ours.length} in ${a.package}`);
  ours.forEach((line, i) => {
    const dependency = gains && line.match(/^([\w-]+)\.workspace = true$/)?.[1];
    const held = swaps.some(([from, to]) => line === from && theirs[i] === to) || swaps.reduce((text, [from, to]) => text.replaceAll(from, to), line) === theirs[i] || (dependency && theirs[i]?.startsWith(`${dependency} = `));
    if (!held) found.push(`${file}:${i + 1} differs outside the list between ${a.package} and ${b.package}`);
  });
  return found;
}

/** A copy's manifest as O2 has it, made from the starter's and the engine's with no text rewritten. */
function manifestOf(starter, name, workspace, commit) {
  const through = spec => typeof spec === 'string' ? spec : { ...spec, path: posix.join('engine/game', spec.path) };
  const tables = table => Object.fromEntries(Object.entries(table).map(([key, value]) => [key, /dependencies$/.test(key)
    ? Object.fromEntries(Object.entries(value).map(([dep, spec]) => [dep, spec?.workspace === true ? through(workspace.workspace.dependencies[dep]) : spec]))
    : value !== null && typeof value === 'object' && !Array.isArray(value) ? tables(value) : value]));
  const manifest = tables(toml(starter, 'Cargo.toml'));
  manifest.package = { ...manifest.package, name, metadata: { 'exact-game': { engine: commit } } };
  return { ...manifest, workspace: { exclude: ['engine'], resolver: '2', package: workspace.workspace.package }, profile: workspace.profile };
}

/** Law 1 over the starter and the copies in `dirs`: every way one is not its starter. */
function lawOne(engine, starterDir, dirs, commit) {
  const starter = stated(starterDir), copies = dirs.map(stated), files = filesOf(engine, relative(engine, starterDir)).map(file => relative(starterDir, join(engine, file)).split('\\').join('/')).sort();
  const workspace = toml(engine, 'game/Cargo.toml'), engineLock = toml(engine, 'game/Cargo.lock').package, found = [];
  const row = p => JSON.stringify([p.name, p.version, p.source ?? null, p.checksum ?? null]), inEngine = new Set(engineLock.map(row));
  for (const copy of copies) {
    const has = walk(copy.dir);
    for (const file of [...files, ...GAINED]) if (!has.includes(file)) found.push(`${copy.package} lacks ${file}`);
    for (const file of has) if (![...files, ...GAINED].includes(file)) found.push(`${copy.package} holds ${file}, which the starter has not`);
    for (const file of files.filter(file => has.includes(file))) {
      if (!REWRITTEN.includes(file) && !readFileSync(join(copy.dir, file)).equals(readFileSync(join(starterDir, file)))) found.push(`${copy.package}'s ${file} is not the starter's, byte for byte`);
      if (!REWRITTEN.includes(file)) continue;
      found.push(...outside(file, starter, copy, file === 'Cargo.toml'));
      if ((statSync(join(copy.dir, file)).mode & 0o777) !== (statSync(join(starterDir, file)).mode & 0o777)) found.push(`${copy.package}'s ${file} has another mode`);
    }
    if (copy.package !== basename(copy.dir) || copy.page !== copy.package) found.push(`${copy.dir} names its crate ${copy.package} and its page ${copy.page}`);
    if (copy.title === starter.title) found.push(`${copy.package} kept the starter's title`);
    try { assert.deepEqual(toml(copy.dir, 'Cargo.toml'), manifestOf(starterDir, copy.package, workspace, commit)); } catch (error) { found.push(`${copy.package}'s manifest is not the starter's with O2's tables: ${error.message.split('\n').slice(0, 12).join(' ')}`); }
    if (existsSync(join(copy.dir, 'Cargo.lock'))) for (const p of toml(copy.dir, 'Cargo.lock').package) if (p.name !== copy.package && !inEngine.has(row(p))) found.push(`${copy.package}'s lock holds ${p.name} ${p.version}, which the engine's lock does not`);
    if (!existsSync(join(copy.dir, 'rust-toolchain.toml')) || read(copy.dir, 'rust-toolchain.toml') !== read(engine, 'rust-toolchain.toml')) found.push(`${copy.package}'s toolchain file is not the engine's`);
    if (!existsSync(join(copy.dir, 'engine')) || realpathSync(join(copy.dir, 'engine')) !== realpathSync(engine)) found.push(`${copy.package}'s link does not lead to the engine`);
  }
  const games = [starter, ...copies];
  for (const game of games) if (!game.logic || BigInt(game.logic.replaceAll('_', '')) === 0n) found.push(`${game.package} states no identity`);
  games.forEach((a, i) => games.slice(i + 1).forEach(b => {
    if (a.logic === b.logic) found.push(`${a.package} and ${b.package} state one identity`);
    if (a === starter) return;
    for (const file of files) if (existsSync(join(a.dir, file)) && existsSync(join(b.dir, file))) found.push(...outside(file, a, b));
    const others = (game, lock = toml(game.dir, 'Cargo.lock').package) => lock.filter(p => p.name !== game.package).map(row);
    if (existsSync(join(a.dir, 'Cargo.lock')) && existsSync(join(b.dir, 'Cargo.lock')) && JSON.stringify(others(a)) !== JSON.stringify(others(b))) found.push(`${a.package} and ${b.package} lock other crates`);
  }));
  return found;
}

const made = (name, under = 'games', kind = '2d') => scaffold({ engine: ENGINE, dir: join(root.dir, under, name), kind, state }).dir;
const STARTER_3D = join(ENGINE, 'game/starter/3d');
const edit = (file, from, to) => { const text = read(file); assert(typeof from === 'string' ? text.includes(from) : from.test(text), `${file} holds ${from}`); writeFileSync(file, text.replace(from, to)); };
const { commit } = state(ENGINE);

describe('law 1: a scaffold is its starter', () => {
  const before = git(ENGINE, 'status', '--porcelain', '--untracked-files=all'), skiff = made('skiff'), heron = made('night-heron');

  test('two games under two names differ from the starter and from each other only in the list', () => {
    assert.deepEqual(lawOne(ENGINE, STARTER, [skiff, heron], commit), []);
    assert.deepEqual([stated(skiff).title, stated(heron).title, stated(heron).crate], ['Skiff', 'Night Heron', 'night_heron']);
    assert.equal(stated(skiff).logic, logicOf('skiff'), 'the number is made from the name');
    assert.equal(stated(made('skiff', 'again')).logic, stated(skiff).logic, 'and is the same wherever a game of that name is made');
    assert.equal(titleOf('night-heron'), 'Night Heron');
  });

  test('two 3d games under two names differ from the 3d starter and from each other only in the list', async () => {
    const lantern = made('lantern', 'games-3d', '3d'), terrace = made('sun-terrace', 'games-3d', '3d');
    assert.deepEqual(lawOne(ENGINE, STARTER_3D, [lantern, terrace], commit), []);
    assert.deepEqual([stated(lantern).title, stated(terrace).title, stated(terrace).crate], ['Lantern', 'Sun Terrace', 'sun_terrace']);
    assert.equal(stated(lantern).logic, logicOf('lantern'));
    for (const dir of [lantern, terrace]) {
      const page = await selectGame(['--game', dir]), game = readGame(dir);
      assert.deepEqual([page.name, page.package, page.own, page.tier, page.seed], [basename(dir), basename(dir), true, 'capabilities', 1]);
      assert.deepEqual([game.own, game.line, game.engine], [true, commit, join(dir, 'engine')]);
    }
  });

  test('new touches no file of the engine, and the build reads each copy as a game of its own', async () => {
    assert.equal(git(ENGINE, 'status', '--porcelain', '--untracked-files=all'), before);
    for (const dir of [skiff, heron]) {
      const page = await selectGame(['--game', dir]), game = readGame(dir);
      assert.deepEqual([page.name, page.package, page.own, page.tier, page.seed], [basename(dir), basename(dir), true, 'simple', 1]);
      assert.deepEqual([game.own, game.line, game.engine], [true, commit, join(dir, 'engine')]);
    }
  });

  test('seeded: an identity copied unchanged is refused, the two games stating one', () => {
    const dir = made('skiff', 'identity');
    edit(join(dir, 'src/lib.rs'), `logic: ${logicOf('skiff')},`, `logic: ${stated(STARTER).logic},`);
    assert.match(lawOne(ENGINE, STARTER, [dir, heron], commit).join('\n'), /^exact-game-starter-2d and skiff state one identity$/m);
    const twin = made('heron', 'identity');
    edit(join(twin, 'src/lib.rs'), `logic: ${logicOf('heron')},`, `logic: ${logicOf('night-heron')},`);
    assert.match(lawOne(ENGINE, STARTER, [heron, twin], commit).join('\n'), /^night-heron and heron state one identity$/m);
  });

  test('seeded: a page left naming the starter\'s package is refused by the build', async () => {
    const dir = made('skiff', 'package');
    edit(join(dir, 'page.mjs'), "package: 'skiff'", "package: 'exact-game-starter-2d'");
    await assert.rejects(selectGame(['--game', dir]), /page\.mjs names the package exact-game-starter-2d, and the crate beside it \(.*skiff\/Cargo\.toml\) is skiff; fix: put page\.mjs beside its game's Cargo\.toml and name that crate's \[package\]\.name/);
    assert.match(lawOne(ENGINE, STARTER, [dir], commit).join('\n'), /^page\.mjs:4 differs outside the list between exact-game-starter-2d and skiff$/m);
  });

  test('seeded: a line changed outside the list, a file added and a file lost are each refused', () => {
    const dir = made('skiff', 'line');
    edit(join(dir, 'tests/game.rs'), 'fn start(', 'fn  start(');
    writeFileSync(join(dir, 'notes.md'), 'more\n');
    rmSync(join(dir, 'examples/drive.rs'));
    const found = lawOne(ENGINE, STARTER, [dir, heron], commit).join('\n');
    assert.match(found, /^tests\/game\.rs:\d+ differs outside the list between exact-game-starter-2d and skiff$/m);
    assert.match(found, /^tests\/game\.rs:\d+ differs outside the list between skiff and night-heron$/m);
    assert.match(found, /^skiff holds notes\.md, which the starter has not$/m);
    assert.match(found, /^skiff lacks examples\/drive\.rs$/m);
  });

  test('seeded: a manifest that keeps an inherited dependency, or gains a table, is refused', () => {
    const kept = made('skiff', 'inherited'), gained = made('skiff', 'table');
    edit(join(kept, 'Cargo.toml'), /^exact-game-core = .*$/m, 'exact-game-core.workspace = true');
    assert.match(lawOne(ENGINE, STARTER, [kept], commit).join('\n'), /^skiff's manifest is not the starter's with O2's tables/m);
    writeFileSync(join(gained, 'Cargo.toml'), `${read(gained, 'Cargo.toml')}\n[features]\nfast = []\n`);
    assert.match(lawOne(ENGINE, STARTER, [gained], commit).join('\n'), /^skiff's manifest is not the starter's with O2's tables/m);
  });

  test('a file outside the list is copied byte for byte, whatever bytes it holds', () => {
    const engine = scratchEngine(join(root.dir, 'bytes')), starter = join(engine, 'game/starter/2d');
    // A picture: bytes that are no text, with the starter's names among them.
    const picture = Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0xff, 0xfe, 0x00, 0x80]), Buffer.from('exact-game-starter-2d Starter 2D exact_game_starter_2d'), Buffer.from([0xc3, 0x28, 0x00])]);
    writeFileSync(join(starter, 'web/mark.png'), picture);
    writeFileSync(join(starter, 'NOTES.md'), 'exact-game-starter-2d is named here, and Starter 2D\r\n');
    const dir = scaffold({ engine, dir: join(root.dir, 'bytes/skiff'), lock: copiedLock, resolved: () => [], state: () => ({ commit, changed: [] }) }).dir;
    assert(readFileSync(join(dir, 'web/mark.png')).equals(picture), 'the picture is the starter\'s, byte for byte');
    assert(readFileSync(join(dir, 'NOTES.md')).equals(readFileSync(join(starter, 'NOTES.md'))), 'and so is a text the list does not name');
    assert.deepEqual(lawOne(engine, starter, [dir], commit), []);
    assert.deepEqual(REWRITTEN.map(file => [file, read(dir, file) !== read(starter, file)]), REWRITTEN.map(file => [file, true]), 'each file the list names is rewritten');
    // Seeded: one byte of the copy's picture changed where both decode to the same character.
    writeFileSync(join(dir, 'web/mark.png'), Buffer.concat([picture.subarray(0, 4), Buffer.from([0xfe]), picture.subarray(5)]));
    assert.deepEqual(lawOne(engine, starter, [dir], commit), ['skiff\'s web/mark.png is not the starter\'s, byte for byte']);
  });

  test.skipIf(process.env.GAME_COPIES !== 'test')('each copy passes its tests with no file edited', async () => {
    for (const dir of [skiff, heron]) await command(['--dir', dir, 'test'], { state, commands: BODIES });
    assert.equal(git(ENGINE, 'status', '--porcelain', '--untracked-files=all'), before);
  }, 3_600_000);
});

describe('what Cargo would compile is the linked engine\'s', () => {
  test('an engine crate that Cargo resolves from outside the linked checkout is refused by every command that builds, whatever the lock says', async () => {
    const dir = made('skiff', 'sourced'), other = join(root.dir, 'sourced/other'), file = join(dir, 'Cargo.toml'), through = path => join(dir, 'engine/game', path);
    const ran = [], commands = Object.fromEntries(['test', 'prove', 'ship', 'guide'].map(name => [name, async () => { ran.push(name); }]));
    // A copy as `new` made it resolves every engine crate inside the checkout, through the link.
    const whole = resolvedPackages(readGame(dir)), inside = whole.filter(p => p.source === null && p.name !== 'skiff');
    assert(inside.length > 10 && inside.every(p => p.manifest.startsWith(`${join(dir, 'engine')}/`)), 'by its path through the link');
    await main(['--dir', dir, 'test'], { state, commands, resolved: () => whole });
    assert.deepEqual(ran.splice(0), ['test']);
    // A crate of the game's own is the game's.
    assert.doesNotThrow(() => sourced(readGame(dir), [...whole, { name: 'skiff-helper', source: null, manifest: join(dir, 'Cargo.toml') }]));
    // The native host from elsewhere: its name, its version and its dependencies, so the lock says nothing of the change.
    for (const from of filesOf(ENGINE, 'game/native')) {
      mkdirSync(join(other, from, '..'), { recursive: true });
      cpSync(join(ENGINE, from), join(other, from));
    }
    writeFileSync(join(other, 'game/native/Cargo.toml'), read(ENGINE, 'game/native/Cargo.toml').replace(/path = "([^"]+)"/g, (_, path) => `path = "${through(join('native', path))}"`));
    writeFileSync(join(other, 'game/Cargo.toml'), read(ENGINE, 'game/Cargo.toml').replace(/^members = \[.*\]$/m, 'members = ["native"]').replace(/path = "([^"]+)"/g, (_, path) => `path = "${through(path)}"`));
    edit(file, 'exact-game-native = { path = "engine/game/native" }', `exact-game-native = { path = "${join(other, 'game/native')}" }`);
    const game = readGame(dir), refusal = `Cargo builds exact-game-native from ${join(other, 'game/native')}, which is outside the engine this game links (${realpathSync(ENGINE)}), so its line says nothing of it; fix: write exact-game-native = { path = "engine/game/native" } in Cargo.toml`;
    assert.doesNotThrow(() => holds(game, state, apart), 'the line and the lock say nothing of it');
    await assert.rejects(main(['--dir', dir, 'test'], { state, commands }), error => error instanceof Refusal && error.message === refusal);
    const elsewhere = whole.map(p => p.name === 'exact-game-native' ? { ...p, manifest: join(other, 'game/native/Cargo.toml') } : p);
    for (const name of ['prove', 'ship']) await assert.rejects(main(['--dir', dir, name], { state, commands, resolved: () => elsewhere }), { message: refusal }, name);
    await main(['--dir', dir, 'guide'], { state, commands, resolved: () => elsewhere });
    assert.deepEqual(ran, ['guide'], 'a command that compiles nothing asks Cargo nothing');
    // A lock that Cargo would change is told apart from it.
    edit(file, '[dev-dependencies]', '[dev-dependencies]\nexact-game-steer = { path = "engine/game/steer" }');
    assert.throws(() => resolvedPackages(readGame(dir)), error => error instanceof Refusal && /^Cargo does not resolve the game under its lock:\n[^]*; fix: where Cargo\.toml gained a dependency, add it to the lock with cargo metadata --format-version 1 > \/dev\/null; otherwise read Cargo's message$/.test(error.message));
  });
});

describe('new refuses before it writes, and a refusal leaves nothing behind', () => {
  const refused = (options, pattern) => assert.throws(() => scaffold({ engine: ENGINE, state, ...options }), error => error instanceof Refusal && pattern.test(error.message) && /; fix: \S/.test(error.message), String(pattern));

  test('a name no crate can have, a directory in use and a place on the wrong side of the engine', () => {
    for (const name of ['Skiff', '2d', 'a--b', 'night_heron', '-x']) {
      refused({ dir: join(root.dir, 'refused', name) }, /cannot name a game's crate; fix: name the directory in lowercase letters, digits and single hyphens/);
      assert(!existsSync(join(root.dir, 'refused', name)));
    }
    // A standard crate, keywords, and the names of Cargo's build directories, which no program may have.
    for (const name of ['test', 'std', 'loop', 'dyn', 'try', 'build', 'deps', 'examples', 'incremental']) {
      refused({ dir: join(root.dir, 'refused', name) }, new RegExp(`^${name} is a name Rust or Cargo keeps, so no game's crate can have it; fix: choose another name for the game$`));
      assert(!existsSync(join(root.dir, 'refused', name)));
    }
    const lockName = toml(ENGINE, 'game/Cargo.lock').package.find(p => p.checksum && /^[a-z][a-z0-9]*$/.test(p.name)).name;
    refused({ dir: join(root.dir, 'refused', lockName) }, /is a crate the engine's lock names; fix: choose another name/);
    const used = join(root.dir, 'used', 'skiff');
    made('skiff', 'used');
    const held = walk(used);
    refused({ dir: used }, /exists and is not an empty directory; fix: name a directory that does not exist yet/);
    assert.deepEqual(walk(used), held);
    refused({ dir: join(ENGINE, 'game/not-made') }, /is inside the engine's workspace; fix: pass --member, or name a directory outside the engine checkout/);
    assert(!existsSync(join(ENGINE, 'game/not-made')));
    refused({ dir: join(root.dir, 'refused', 'skiff'), member: true }, /a member is a directory under .*game, and .* is not; fix: name one there, or leave --member out/);
    refused({ dir: join(root.dir, 'refused', 'skiff'), kind: '4d' }, /the engine has no starter "4d"; fix: name one of 2d, 3d with --starter/);
    assert(!existsSync(join(root.dir, 'refused')));
  });

  test('a member whose name is another game\'s page is refused before anything is written', () => {
    const engine = scratchEngine(join(root.dir, 'shadow')), members = read(engine, 'game/Cargo.toml');
    assert.throws(() => scaffold({ engine, dir: join(engine, 'game/starter-2d'), member: true }), error => error instanceof Refusal && error.message === 'starter-2d is the name of the page of game/starter/2d, and one name selects one page; fix: choose another name for the game');
    assert.deepEqual([existsSync(join(engine, 'game/starter-2d')), read(engine, 'game/Cargo.toml')], [false, members]);
  });

  test('two pages of one name are refused where the page table is made, and ship names a game by its directory', async () => {
    const starter = { dir: 'game/starter/2d', page: { name: 'starter-2d', tier: 'simple' } }, shadow = { dir: 'game/starter-2d', page: { name: 'starter-2d', tier: 'whole' } };
    assert.deepEqual(gamesOf([starter, { dir: 'game/core', page: false }]), { 'starter-2d': { name: 'starter-2d', tier: 'simple', dir: 'game/starter/2d' } });
    assert.throws(() => gamesOf([starter, shadow]), { message: 'game/starter/2d/page.mjs and game/starter-2d/page.mjs both name their page starter-2d, and --game starter-2d would build one and say nothing of the other; fix: give one of them another name' });
    // Seeded: the table that keeps the last of two.
    assert.equal(Object.fromEntries([starter, shadow].map(m => [m.page.name, { ...m.page, dir: m.dir }]))['starter-2d'].dir, 'game/starter-2d');
    const member = readGame(STARTER), own = readGame(made('skiff', 'named')), allowance = ['--record-allowance', '10240', 'the prebuilt std'];
    assert.deepEqual(deliveries(member, allowance).map(args => args.slice(0, 2)), [['--game', 'game/starter/2d'], ['--game', 'game/starter/2d']]);
    assert.deepEqual(JSON.stringify(await selectGame(deliveries(member)[0])), JSON.stringify(await selectGame(['--game', 'starter-2d'])), 'which the build reads as the page it reads by name');
    assert.deepEqual(deliveries(own, allowance).map(args => args.toSpliced(2, 2)), [['--game', own.dir, ...allowance, '--check', '--record'], ['--game', own.dir, '--check', '--record']]);
    for (const game of [member, own]) for (const adapter of ['hardware', 'software']) {
      const check = ['--webgpu', adapter];
      assert.deepEqual(deliveries(game, allowance, check), deliveries(game, allowance).map(args => [...args, ...check]));
    }
  });

  test('ship builds its second delivery on the engine\'s pinned nightly by name, whatever toolchain the environment names', async () => {
    const { NIGHTLY, selectToolchain } = await import('../../web/build.mjs'), env = { EXACT_GAME_WEB_TOOLCHAIN: 'stable' }, [stable, nightly] = deliveries(readGame(STARTER));
    assert.deepEqual([stable, nightly].map(args => selectToolchain(args, env).name), ['stable', NIGHTLY]);
    assert.deepEqual([stable.slice(2, 4), nightly.slice(2, 4)], [['--toolchain', 'stable'], ['--toolchain', NIGHTLY]]);
    // Seeded: a delivery that names no toolchain is built on whichever the environment names.
    assert.equal(selectToolchain(nightly.toSpliced(2, 2), env).name, 'stable');
    const engine = scratchEngine(join(root.dir, 'nightly'));
    assert.throws(() => deliveries(readGame(join(engine, 'game/starter/2d'))), error => error instanceof Refusal && /game\/web\/build\.mjs does not state the engine's pinned nightly; fix: state it there as export const NIGHTLY = 'nightly-YYYY-MM-DD';$/.test(error.message));
  });

  test('an engine no commit names, and a lock Cargo does not resolve', () => {
    const dir = join(root.dir, 'unnamed', 'skiff');
    refused({ dir, state: () => ({ commit, changed: ['game/core/src/lib.rs', 'gpu/a', 'bun.lock', 'package.json'] }) }, /^4 of the engine's build inputs differ from its commit \(game\/core\/src\/lib\.rs, gpu\/a, bun\.lock, …\), so no commit names this engine; fix: commit them, or make a member of this checkout with --member$/);
    refused({ dir, lock: () => { throw new Refusal('Cargo did not resolve the game against its engine', 'read Cargo\'s message'); } }, /Cargo did not resolve/);
    assert(!existsSync(dir), 'what was written before the refusal is removed');
  });

  test('a starter that states its identity twice, or its page\'s name off its own line, is refused', () => {
    const engine = scratchEngine(join(root.dir, 'starters')), lib = join(engine, 'game/starter/2d/src/lib.rs'), page = join(engine, 'game/starter/2d/page.mjs');
    const copy = dir => scaffold({ engine, dir: join(root.dir, 'starters', dir, 'skiff'), lock: copiedLock, resolved: () => [], state: () => ({ commit, changed: [] }) });
    assert.deepEqual(copy('good').wrote.filter(file => GAINED.includes(file)), GAINED);
    // A contextual keyword names a crate as any word does: a copy named `union` builds and passes its tests.
    for (const name of ['union', 'auto', 'default']) assert.equal(scaffold({ engine, dir: join(root.dir, 'starters/contextual', name), lock: copiedLock, resolved: () => [], state: () => ({ commit, changed: [] }) }).name, name);
    const text = read(lib);
    writeFileSync(lib, text.replace(/^(\s*logic: 0x[0-9a-f_]+,)$/m, '$1\n$1'));
    assert.throws(() => copy('twice'), /does not state its identity's logic number once; fix: write `logic: 0x…,` on a line of its own/);
    writeFileSync(lib, text);
    edit(page, "  name: 'starter-2d',\n", "  name:\n    'starter-2d',\n");
    assert.throws(() => copy('name'), /page\.mjs does not state its name and title each on a line of its own; fix: write name: '…', and title: '…'/);
    assert(!existsSync(join(root.dir, 'starters/twice')) && !existsSync(join(root.dir, 'starters/name')));
  });

  test('the command line names one directory, and says what it wrote', async () => {
    await assert.rejects(main(['new'], { cwd: root.dir, state, commands: BODIES }), /new takes one directory; fix: usage: game new <dir>/);
    await assert.rejects(main(['new', 'a', 'b'], { cwd: root.dir, state, commands: BODIES }), /new takes one directory/);
    const copy = await main(['new', 'typed/skiff', '--starter', '2d'], { cwd: root.dir, state, commands: BODIES });
    assert.deepEqual([copy.name, copy.dir, copy.commit], ['skiff', join(root.dir, 'typed/skiff'), commit]);
    assert.deepEqual(copy.wrote, walk(copy.dir));
  });

  test('a member copy for a check is made in a directory of the check\'s own, and a directory that was there survives it', async () => {
    const engine = scratchEngine(join(root.dir, 'member')), taken = join(engine, 'game/member-copy'), members = read(engine, 'game/Cargo.toml');
    /** Whether an author's file under `game/` outlives a member copy made with `own`, and what the copy did. */
    const outlives = async own => {
      mkdirSync(taken, { recursive: true });
      writeFileSync(join(taken, 'kept.txt'), 'an author\'s file\n');
      const ran = await withMember(engine, '2d', (copy, dir) => ({ dir, listed: toml(engine, 'game/Cargo.toml').workspace.members.includes(basename(dir)), wrote: copy.wrote }), own).catch(error => error);
      return { ran, kept: existsSync(join(taken, 'kept.txt')), members: read(engine, 'game/Cargo.toml') === members };
    };
    const own = await outlives(ownDirectory);
    assert.deepEqual([own.kept, own.members, own.ran.listed, existsSync(own.ran.dir)], [true, true, true, false], String(own.ran));
    assert(own.ran.dir !== taken && own.ran.wrote.includes('page.mjs'), 'the copy was made, and elsewhere');
    // Seeded: a directory named by the check, not made by it, is removed whatever it held.
    const named = await outlives(parent => ({ dir: join(parent, 'member-copy'), remove: () => rmSync(join(parent, 'member-copy'), { recursive: true, force: true }) }));
    assert.deepEqual([named.kept, named.members], [false, true]);
    assert.match(String(named.ran), /member-copy exists and is not an empty directory; fix: name a directory that does not exist yet/);
  });
});
