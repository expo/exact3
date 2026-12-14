import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, test } from 'bun:test';
import { assertTierLinks, CEILING, EMBED, games, pageSeams, readPage } from '../pages.mjs';
import { NIGHTLY, countsTowardRuntimeBudget, refusalSources, selectGame, selectToolchain } from '../build.mjs';
import { appended } from '../../dev/place.mjs';
import { deviceSeams } from '../device-seams.mjs';
import { BUILDS as IDENTITY_BUILDS, differences, main as identityMain } from './identity.mjs';
import { pageBuild } from './page.mjs';

/** The games a build's source names: by `game.name ===`, or by a game's name or title anywhere in it. */
export function gamesNamed(source) {
  const named = Object.values(games).filter(g => [g.name, g.title].some(n => new RegExp(`\\b${n.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}\\b`, 'i').test(source)));
  return [...(source.includes('game.name ===') ? ['game.name ==='] : []), ...named.map(g => g.name)];
}

describe('the build reads every game from its description', () => {
  test('an app packaging its HUD outside the repository root sees the same workspace pages', () => {
    const pages = JSON.stringify(join(import.meta.dir, '../pages.mjs'));
    const result = Bun.spawnSync([process.execPath, '-e',
      `import { games } from ${pages}; console.log(JSON.stringify(Object.keys(games)))`,
    ], { cwd: tmpdir() });
    assert.equal(result.exitCode, 0, result.stderr.toString());
    assert.deepEqual(JSON.parse(result.stdout), Object.keys(games));
  });

  test('build.mjs names no game, and a seeded branch for one is refused', async () => {
    const source = await readFile('game/web/build.mjs', 'utf8');
    assert.deepEqual(gamesNamed(source), []);
    const seeded = "if (game.name === 'lantern-field') html = '';\n" + source;
    assert.deepEqual(gamesNamed(seeded), ['game.name ===', 'lantern-field']);
    assert.deepEqual(gamesNamed('// Drift\n' + source), ['drift']);
  });

  test('each description is at most 60 lines, and names a package of the workspace', async () => {
    assert(Object.keys(games).length >= 3, Object.keys(games).join());
    for (const game of Object.values(games)) {
      const lines = (await readFile(`${game.dir}/page.mjs`, 'utf8')).trimEnd().split('\n').length;
      assert(lines <= 60, `${game.dir}/page.mjs is ${lines} lines`);
      assert.equal((await readPage(game.dir)).name, game.name);
    }
  });

  test('standalone examples own their source and shared runtime additions count by default', () => {
    for (const file of ['examples/canvas2d/src/main.rs', 'examples/another/host.mjs', 'examples/canvas2d/offline.test.mjs']) {
      assert.equal(countsTowardRuntimeBudget(file), false, file);
    }
    for (const file of ['src/devices.rs', 'device-seams.mjs', 'new-runtime/reader.mjs', 'src/examples/parser.rs']) {
      assert.equal(countsTowardRuntimeBudget(file), true, file);
    }
  });
});

describe('a description is refused before anything compiles', () => {
  const good = `export default {
  name: 'seeded', package: 'exact-game-web-fixture', title: 'Seeded', tier: 'simple',
  start: options => ({ bodies: options.bodies ?? 64 }),
  keys: { Space: 'gust' },
};
`;
  // A description is read beside its crate: each seed's directory holds the fixture's package name.
  const crate = '[package]\nname = "exact-game-web-fixture"\n';
  const refusal = async (text, dir, manifest = crate) => {
    await writeFile(join(dir, 'page.mjs'), text);
    if (manifest) await writeFile(join(dir, 'Cargo.toml'), manifest);
    return readPage(dir).then(() => null, error => String(error));
  };
  const refused = async (root, text, manifest) => refusal(text, await mkdtemp(join(root, 'seed-')), manifest);

  test('the seeds: a field missing, a tier unknown, a package outside the workspace, a start or keys of another form', async () => {
    const root = await mkdtemp(join(tmpdir(), 'exact-game-page-'));
    try {
      const seeds = [
        ['good', good, null],
        ['frame rate', good.replace('  keys:', '  frameRate: true, keys:'), null],
        ['rate disabled', good.replace('  keys:', '  frameRate: false, keys:'), null],
        ['rate as text', good.replace('  keys:', "  frameRate: 'false', keys:"), /frameRate.*boolean/],
        ['devices with a whole-game embed', good.replace("'simple'", "'whole'").replace("keys: { Space: 'gust' }", "devices: true, embed: { html: 'hud.html', command: 'control' }"), null],
        ['read-only embed', good.replace('  keys:', "  embed: { html: 'web/embed.html' },\n  keys:"), null],
        ['non-string command', good.replace('  keys:', "  embed: { html: 'web/embed.html', command: 3 },\n  keys:"), /embed is invalid/],
        ['no tier', good.replace(" tier: 'simple',", ''), /page\.mjs has no tier; fix: add tier: simple \| sound \| capabilities \| whole/],
        ['no start', good.replace(/ {2}start: .*\n/, ''), /page\.mjs has no start; fix: add start: options => \(\{ \.\.\.its arguments \}\)/],
        ['tier', good.replace("tier: 'simple'", "tier: 'huge'"), /names the tier "huge"; fix: name one of simple, sound, capabilities, whole/],
        // A name every object inherits is not a tier; nor is a tier that is not a string.
        ['tier inherited', good.replace("tier: 'simple'", "tier: 'constructor'"), /names the tier "constructor"; fix: name one of simple, sound, capabilities, whole/],
        ['tier not a string', good.replace("tier: 'simple'", 'tier: { toString: () => "simple" }'), /names the tier \{\}; fix: name one of/],
        ['check module without exports', good.replace('  keys:', "  check: { example: 'probes', wasm: 'probes.wasm', module: 'web/check.mjs' },\n  keys:"), /page\.mjs has check\.module and no check\.exports; fix: add check\.exports: \['the names the page imports from web\/check\.mjs'\]/],
        ['check exports not names', good.replace('  keys:', "  check: { example: 'probes', wasm: 'probes.wasm', module: 'web/check.mjs', exports: 'drive' },\n  keys:"), /has check\.module and no check\.exports/],
        ['async start', good.replace('start: options =>', 'start: async options =>'), /start is not written options => \(\{ \.\.\. \}\)/],
        ['package not beside', good.replace('exact-game-web-fixture', 'exact-game-absent'), /names the package exact-game-absent, and the crate beside it \(.*\/Cargo\.toml\) is exact-game-web-fixture; fix: put page\.mjs beside its game's Cargo\.toml and name that crate's \[package\]\.name/],
        ['package', good.replace('exact-game-web-fixture', 'exact-game-absent'), /names the package exact-game-absent, which no member of game\/Cargo\.toml is; fix: name the game's package, and list its directory/, '[package]\nname = "exact-game-absent"\n'],
        ['no crate beside', good, /names the package exact-game-web-fixture, and the crate beside it \(.*\/Cargo\.toml\) is absent; fix: put page\.mjs beside/, ''],
        ['start', good.replace('options => ({ bodies: options.bodies ?? 64 })', 'o => ({ bodies: 1 })'), /start is not written options => \(\{ \.\.\. \}\); fix: write it so/],
        ['keys', good.replace("{ Space: 'gust' }", "{ Space: \"it's\" }"),/keys are not key codes to action names; fix: write keys:/],
        ['away without store', good.replace('  keys:', "  away: { topic: 'away', most: 1 },\n  keys:"), null],
        ['zero away span', good.replace('  keys:', "  store: { save: 'save', settings: 'settings', persist: false }, away: { topic: 'away', most: 0 },\n  keys:"), /away is invalid/],
        ['same store names', good.replace('  keys:', "  store: { save: 'slot', settings: 'slot', persist: false },\n  keys:"), /store save and settings names are the same; fix: give each a distinct name/],
      ];
      // Each seed is a directory of its own: a module is read once by its path.
      for (const [name, text, expected, manifest] of seeds) {
        const found = await refused(root, text, manifest);
        if (expected) assert.match(found ?? 'accepted', expected, name);
        else assert.equal(found, null, name);
      }
      // Belfry's description naming the fixture's package would build the fixture and serve it as Belfry.
      const belfry = await readFile(`${games.belfry.dir}/page.mjs`, 'utf8'), manifest = await readFile(`${games.belfry.dir}/Cargo.toml`, 'utf8');
      assert.equal(await refused(root, belfry, manifest), null);
      assert.match(await refused(root, belfry.replace("package: 'exact-game-belfry'", "package: 'exact-game-web-fixture'"), manifest) ?? 'accepted', /names the package exact-game-web-fixture, and the crate beside it \(.*\) is exact-game-belfry/);
      // Through the build: refused before any command runs.
      const dir = await mkdtemp(join(root, 'seed-'));
      await writeFile(join(dir, 'page.mjs'), good.replace(" tier: 'simple',", ''));
      await writeFile(join(dir, 'Cargo.toml'), crate);
      const child = Bun.spawn([process.execPath, 'game/web/build.mjs', '--game', dir, '--development'], { stdout: 'pipe', stderr: 'pipe' });
      const [code, err] = await Promise.all([child.exited, new Response(child.stderr).text()]);
      assert.notEqual(code, 0);
      assert.match(err, /page\.mjs has no tier; fix: add tier:/);
      assert.doesNotMatch(err, /Compiling|Finished/);
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

  test('start stands alone: a name but options and BigInt, this, arguments, import, a call or a function is refused at its line and column', async () => {
    const root = await mkdtemp(join(tmpdir(), 'exact-game-page-'));
    // What the worker does with start: evaluates its object where the worker's own names are in scope.
    const pasted = text => new Function('options', 'held', 'seed', 'wasm', 'canvas', 'facts', `return ${text.match(/start: options => (\(\{.*\}\)),\n/)[1]};`);
    const at = (text, needle) => { const before = text.slice(0, text.indexOf(needle, text.indexOf('start:'))).split('\n'); return `${before.length}:${before.at(-1).length + 1}`; };
    try {
      // The reviewers' two seeds: a constant of the description's module, which the worker has not, so the page throws
      // when it opens; and a name of the worker's, which the pasted object reads silently, so the game starts paused.
      const constant = `const DEFAULT_BODIES = 64;\n${good.replace('options.bodies ?? 64', 'options.bodies ?? DEFAULT_BODIES')}`;
      const captured = good.replace('options.bodies ?? 64 })', 'options.bodies ?? 64, rest: held })');
      assert.throws(() => pasted(constant)({}, true), { name: 'ReferenceError' });
      assert.equal(pasted(captured)({}, true).rest, true);
      const inline = value => good.replace('options.bodies ?? 64', value);
      const seeds = [
        ['constant', constant, [['the name DEFAULT_BODIES', 'DEFAULT_BODIES']]],
        ['worker name', captured, [['the name held', 'held']]],
        ['shorthand', `const bodies = 64;\n${good.replace('{ bodies: options.bodies ?? 64 }', '{ bodies }')}`, [['the name bodies', 'bodies']]],
        ['this', inline('this.bodies'), [['this', 'this']]],
        ['arguments', inline('arguments[0].bodies'), [['the name arguments', 'arguments']]],
        ['import.meta', inline('import.meta.url'), [['import.meta', 'import.meta']]],
        ['import()', inline("import('./x.mjs')"), [['import()', 'import(']]],
        ['call', inline('Math.max(options.bodies, 1)'), [['a call', 'Math'], ['the name Math', 'Math']]],
        ['function', inline('(n => n)(options.bodies)'), [['a call', '(n =>'], ['a function', 'n =>']]],
      ];
      for (const [name, text, found] of seeds) {
        const refusal = await refused(root, text);
        const want = `page.mjs's start does not stand alone: ${found.map(([what, needle]) => `${what} at ${at(text, needle)}`).join(', ')}; fix: write the value inline, or take it from options`;
        assert((refusal ?? 'accepted').includes(want), `${name}: ${refusal} lacks ${want}`);
      }
      // A call of BigInt, a member of options and the keys of the object stand alone.
      assert.equal(await refused(root, inline('BigInt(options.panic ?? 0), rest: !!options.rest, held: options.held')), null);
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

  test('a page\'s seams are written once, as its description writes them; a missing or doubled seam is refused', async () => {
    const drift = await selectGame(['--game', 'drift', '--check', '--store']);
    const sources = { './host.mjs': 'PAGE_KEYS_SETUP\n  /* PAGE_KEYS */\n  /* PAGE_KEYS_END */\n /* PAGE_STORE_OPTIONS */ /* PAGE_STORE_STARTED */ /* PAGE_DEVICES_GAMEPAD */ /* PAGE_STORE_API */ /* PAGE_DEVICES_API */ /* PAGE_STORE_CLOSE */ /* PAGE_SAVE */', './worker.mjs': '/* PAGE_STORE_RESTORE */ /* PAGE_DEVICES_INSTALL */ /* PAGE_DEVICES_CASES */ /* PAGE_AWAY */ null PAGE_START' };
    pageSeams(sources, drift);
    assert.match(sources['./host.mjs'], /import\('\.\/store\.mjs'\).*worker\.terminate.*reject.*keeper\.controls.*keeper\.close/s);
    assert.match(sources['./worker.mjs'], /import\('\.\/store\.mjs'\).*options\.stored.*bodies: options\.bodies/);
    assert.throws(() => pageSeams({ './host.mjs': 'const keys = {};\n  /* PAGE_KEYS */\n  /* PAGE_KEYS_END */\n /* PAGE_DEVICES_API */', './worker.mjs': '/* PAGE_DEVICES_INSTALL */ /* PAGE_DEVICES_CASES */ PAGE_START' }, drift), /host\.mjs holds no single PAGE_KEYS_SETUP/);
    assert.throws(() => pageSeams({ './host.mjs': 'PAGE_KEYS_SETUP\n  /* PAGE_KEYS */\n  /* PAGE_KEYS_END */\n /* PAGE_STORE_OPTIONS */ /* PAGE_STORE_STARTED */ /* PAGE_DEVICES_GAMEPAD */ /* PAGE_STORE_API */ /* PAGE_DEVICES_API */ /* PAGE_STORE_CLOSE */ /* PAGE_SAVE */', './worker.mjs': '/* PAGE_STORE_RESTORE */ /* PAGE_DEVICES_INSTALL */ /* PAGE_DEVICES_CASES */ PAGE_START PAGE_START' }, drift), /worker\.mjs holds no single PAGE_START/);
    for (const file of ['host.mjs', 'worker.mjs']) assert.doesNotMatch(await readFile(`game/web/${file}`, 'utf8'), /'(?:right|gust|ring)'|bodies:/, `${file} holds a game's keys or arguments`);
  });

  test('a page with no device rules keeps no line of the device seams; a seam that leaves its line behind is refused', async () => {
    const read = async () => Object.fromEntries(await Promise.all(['host.mjs', 'worker.mjs'].map(async file => [`./${file}`, await readFile(`game/web/${file}`, 'utf8')])));
    const fill = (into, seams) => { for (const [id, seam, text] of seams) into[id] = into[id].replace(seam, () => text); };
    const sources = await read(), seeded = await read(), seams = deviceSeams(sources, { devices: false });
    const without = Object.fromEntries(Object.entries(await read()).map(([id, text]) => [id, text.replace(/^ *\/\* PAGE_(?:KEYS|KEYS_END|DEVICES_\w+) \*\/\n/gm, '')]));
    assert.equal(seams.length, 6);
    fill(sources, seams);
    assert.deepEqual(sources, without);
    // The seed: seams that are their marks alone, which leave each line's indentation where it stood.
    fill(seeded, seams.map(([id, seam, text]) => [id, seam.trim(), text]));
    for (const id of Object.keys(without)) assert.notEqual(seeded[id], without[id], id);
  });
});

/** The guide's worked example of a page is a description in the tree, as written. */
export const guideExample = (guide, description) => guide.includes('```js\n' + description + '```');
test('the guide\'s worked page is Belfry\'s description, and a seeded edit of either is refused', async () => {
  const guide = await readFile('game/GUIDE.md', 'utf8'), description = await readFile(`${games.belfry.dir}/page.mjs`, 'utf8');
  assert(guideExample(guide, description), 'GUIDE.md section 14 shows Belfry\'s page.mjs as written; fix: copy it there');
  assert(!guideExample(guide.replace("tier: 'whole'", "tier: 'capabilities'"), description));
  assert(!guideExample(guide, description.replace("KeyR: 'restart'", "KeyR: 'reset'")));
});

test('the guide and Plant Life warn that reset permanently discards an uncopied save before reset runs', async () => {
  const guide = await readFile('game/GUIDE.md', 'utf8'), plant = await readFile('game/fixtures/plant-life/web/index.html', 'utf8');
  assert.match(guide, /forget\(\).*permanently discards the refused save that could not be kept/);
  assert.match(plant, /confirm\([^)]*permanently discards any save that could not be kept[^)]*\).*await game\.forget\(\)/s);
  assert.doesNotMatch(plant.replace(/confirm\([^)]*\)/s, ''), /permanently discards any save that could not be kept/);
});

test('the byte-identity table names each file that changed, went missing or is new, and nothing else', () => {
  const then = { 'host.mjs': 'a', 'fixture.wasm': 'b', 'check/probes.wasm': 'c' };
  assert.deepEqual(differences(then, { ...then }), []);
  // The seeds: one byte of a file moved, a file gone, a file added.
  assert.deepEqual(differences(then, { ...then, 'host.mjs': 'z' }), ['host.mjs: changed']);
  const { 'check/probes.wasm': _, ...less } = then;
  assert.deepEqual(differences(then, { ...less, 'extra.mjs': 'd' }), ['check/probes.wasm: missing', 'extra.mjs: new']);
});

describe('a page claims no lower tier than its links', () => {
  test('each page\'s recorded ledger is admitted by its tier, and a lower tier is refused naming the crates and the tier to write', async () => {
    const ledgers = JSON.parse(await readFile('game/web/bytes-ledger-recorded.json', 'utf8'));
    const rows = { drift: ledgers.nightly.rows, 'lantern-field': ledgers['lantern-field'].rows, sounding: ledgers['sounding-nightly'].rows, belfry: ledgers['belfry-nightly'].rows };
    const page = Object.fromEntries(await Promise.all(Object.keys(rows).map(async name => [name, await readPage(games[name].dir)])));
    for (const [name, linked] of Object.entries(rows)) assertTierLinks(page[name], linked);
    assert.deepEqual(Object.fromEntries(Object.entries(page).map(([name, p]) => [name, [p.tier, p.ceiling]])), {
      drift: ['simple', 160 * 1024], 'lantern-field': ['capabilities', 220 * 1024], sounding: ['sound', 208 * 1024], belfry: ['whole', 300 * 1024],
    });
    // The seeds: a page that links the mixer in a tier without sound, capability crates in simple, and a whole game's in either.
    const sound = 'exact-game-audio \\(sound\\), exact-game-sound \\(sound\\), exact-game-web-sound \\(sound\\)';
    assert.throws(() => assertTierLinks(page.drift, rows.sounding), new RegExp(`drift's page links ${sound}, which its tier simple does not admit; fix: write tier: 'sound' in game/web/fixture/page\\.mjs`));
    assert.throws(() => assertTierLinks(page.drift, rows['lantern-field']), /drift's page links exact-game-collide \(capabilities\), .*exact-game-post \(capabilities\), which its tier simple does not admit; fix: write tier: 'capabilities'/);
    assert.throws(() => assertTierLinks({ ...page['lantern-field'], tier: 'sound' }, rows['lantern-field']), /which its tier sound does not admit; fix: write tier: 'capabilities'/);
    assert.throws(() => assertTierLinks({ ...page['lantern-field'], tier: 'capabilities' }, { ...rows['lantern-field'], 'code/exact-game-audio': 1 }), /links exact-game-audio \(sound\), which its tier capabilities does not admit; fix: write tier: 'whole'/);
    assert.throws(() => assertTierLinks({ ...page.belfry, tier: 'capabilities' }, rows.belfry), /links exact-game-audio \(sound\), .*exact-game-clips \(whole\), exact-game-tiles \(whole\), which its tier capabilities does not admit; fix: write tier: 'whole'/);
  });
});

// The bridge page built with its mount and without it, at one path, read 164,534 and 161,730 bytes
// on nightly and 185,354 and 182,550 on stable: the mount is 2,804 on both.
const MOUNT = 2804;
// A page an app mounts may add the next kibibyte above that to its tier. No two recorded rows read the
// mount: the bridge's game is not the plain page's, and each has bytes the other lacks. The mount's size is
// held by the source ceilings of the embed and the host (`embed.test.mjs`), and read again, with and
// without it at one path, when the mount changes.
const mountAllowance = allowance => allowance === (Math.floor(MOUNT / 1024) + 1) * 1024;
test("an app mount adds the next kibibyte above the mount's cost", () => {
  assert(mountAllowance(EMBED));
  assert(!mountAllowance(6 * 1024), 'the seeded blanket allowance is refused');
  assert(!mountAllowance(MOUNT), 'the seeded allowance of the bare cost is refused');
});

test('a page\'s refusal table is the engine\'s rows and its own game\'s, and no other game\'s', () => {
  const files = game => refusalSources(game).map(([path]) => path), lantern = join(games['lantern-field'].dir, 'src/refusal.rs');
  assert.deepEqual(files(games['lantern-field']).slice(-2), [lantern, 'game/audio/src/refusal.rs']);
  for (const name of ['drift', 'sounding', 'belfry']) assert.deepEqual(files(games[name]), files(games['lantern-field']).filter(f => f !== lantern), name);
  // The seed: a second game that states refusals changes its own table and no other page's.
  const stated = { ...games.belfry, refusals: { file: 'src/refusal.rs', count: 1 } }, own = join(games.belfry.dir, 'src/refusal.rs');
  assert.deepEqual(files(stated), [...files(games.drift).slice(0, -1), own, 'game/audio/src/refusal.rs']);
  for (const name of ['drift', 'sounding', 'lantern-field']) assert(!files(games[name]).includes(own), name);
  // A page played by its game's own bindings names the device rules' refusals (a rebinding's among them), and no other page does.
  for (const [name, game] of Object.entries(games)) assert.equal(files(game).includes('game/session/src/devices.rs'), !!game.devices, name);
  assert(Object.values(games).some(game => game.devices), 'a page plays by its game\'s own bindings');
});

test('a check page is its description\'s page, with a store only where the description declares one; only --check --store selects a store page', async () => {
  // A check page keeps what its description states of a store: the description's own, and the durable table with it.
  const own = (name, candidate) => {
    assert.deepEqual(candidate.store, games[name].store, name);
    assert.equal(refusalSources(candidate).some(([path]) => path === 'game/durable/src/refusal.rs'), games[name].store !== undefined, name);
  };
  const stored = Object.keys(games).filter(name => games[name].store);
  assert(stored.includes('plant-life') && stored.length < Object.keys(games).length, 'a game that keeps its world declares a store, and the others none');
  for (const name of Object.keys(games)) {
    const shipped = await selectGame(['--game', name]);
    const ordinary = await selectGame(['--game', name, '--check']);
    assert.deepEqual(ordinary, shipped);
    own(name, ordinary);
    // Seeds: a check page given a store its description does not declare, or one that drops the store it declares.
    assert.throws(() => own(name, { ...ordinary, store: ordinary.store ? undefined : { save: 'whole-save', settings: 'player-settings', persist: true } }));
    if (!ordinary.check?.instrument) {
      await assert.rejects(selectGame(['--game', name, '--check', '--store']), /--store needs --check and an instrumented game/);
      continue;
    }
    const kept = await selectGame(['--game', name, '--check', '--store']);
    const accepts = candidate => {
      assert.equal(candidate.entry, ordinary.check.store);
      assert.equal(candidate.dist, `${ordinary.dist}-kept`);
      assert.equal(candidate.ceiling, ordinary.ceiling + 2 * 1024);
      assert.deepEqual(candidate.record, { nightly: `${name}-kept-nightly`, stable: `${name}-kept-stable` });
      assert.deepEqual(candidate.store, { save: 'whole-save', settings: 'player-settings', persist: true });
      assert(refusalSources(candidate).some(([path]) => path === 'game/durable/src/refusal.rs'));
    };
    accepts(kept);
    // Seeds: the ordinary entry, output, record or ceiling is reused, or the store is omitted.
    for (const field of ['entry', 'dist', 'record', 'ceiling', 'store']) {
      assert.throws(() => accepts({ ...kept, [field]: ordinary[field] }));
    }
    await assert.rejects(selectGame(['--game', name, '--store']), /--store needs --check and an instrumented game/);
  }
});

describe('the byte-identity command compares something, or is refused before it builds or writes', () => {
  const run = async args => {
    const child = Bun.spawn([process.execPath, 'game/web/tests/identity.mjs', ...args], { stdout: 'pipe', stderr: 'pipe' });
    const [code, err] = await Promise.all([child.exited, new Response(child.stderr).text()]);
    return { code, err };
  };
  test('a selector that matches nothing, an empty table and a recording of no game are refused, through the command', async () => {
    const root = await mkdtemp(join(tmpdir(), 'exact-game-identity-test-'));
    try {
      const typo = await run(['compare', 'game/web/tests/identity.json', 'drfit']);
      assert.notEqual(typo.code, 0);
      assert.match(typo.err, /drfit selects no row of the table; fix: name one of drift, lantern-field, sounding/);
      // A row's game and its build is one name; a word of it alone is no game.
      assert.match((await run(['compare', 'game/web/tests/identity.json', 'drift', 'nightly'])).err, /nightly selects no row/);
      await writeFile(join(root, 'empty.json'), '{}\n');
      const empty = await run(['compare', join(root, 'empty.json')]);
      assert.notEqual(empty.code, 0);
      assert.match(empty.err, /holds no row; fix: record one/);
      const none = await run(['record', join(root, 'none.json')]);
      assert.notEqual(none.code, 0);
      assert.match(none.err, /record names no game; fix: name each game to record/);
      assert.equal(await Bun.file(join(root, 'none.json')).exists(), false);
      assert.match((await run(['record', join(root, 'none.json'), 'drfit'])).err, /no game drfit; fix: name one of/);
      for (const { err } of [typo, empty, none]) assert.doesNotMatch(err, /Compiling|recorded /);
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

  test('its verdict: each selected row is built once and a differing file fails the command; a recording is every build of each game named', async () => {
    const root = await mkdtemp(join(tmpdir(), 'exact-game-identity-test-'));
    try {
      const table = JSON.parse(await readFile('game/web/tests/identity.json', 'utf8')), built = [];
      const same = async (game, build) => { built.push(`${game} ${build}`); return table[`${game} ${build}`]; };
      assert.deepEqual(await identityMain(['compare', 'game/web/tests/identity.json', 'drift', 'sounding nightly'], same), { 'drift nightly': [], 'drift stable': [], 'drift development': [], 'sounding nightly': [] });
      assert.deepEqual(built, ['drift nightly', 'drift stable', 'drift development', 'sounding nightly']);
      // The seed: one file of one row moved.
      const moved = async (game, build) => ({ ...table[`${game} ${build}`], ...(build === 'stable' ? { 'refusals.json': 'moved' } : {}) });
      await assert.rejects(identityMain(['compare', 'game/web/tests/identity.json', 'drift'], moved), /a page's files differ: .*"drift stable":\["refusals\.json: changed"\]/);
      await identityMain(['record', join(root, 'one.json'), 'drift'], same);
      assert.deepEqual(Object.keys(JSON.parse(await readFile(join(root, 'one.json'), 'utf8'))), ['drift nightly', 'drift stable', 'drift development']);
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

  test('each build names its toolchain, so the environment cannot relabel a row', () => {
    for (const [build, args] of Object.entries(IDENTITY_BUILDS)) if (build !== 'development') {
      assert.equal(selectToolchain(args, { EXACT_GAME_WEB_TOOLCHAIN: build === 'stable' ? NIGHTLY : 'stable' }).name, build === 'stable' ? 'stable' : NIGHTLY, build);
    }
  });
});

test('a browser check builds each profile with its seed, the development profile too', () => {
  for (const profile of ['development', 'nightly', 'stable']) {
    const args = pageBuild('belfry', profile, 'key-does-nothing');
    if (profile !== 'development') {
      const other = profile === 'nightly' ? 'stable' : NIGHTLY;
      assert.equal(selectToolchain(args, { EXACT_GAME_WEB_TOOLCHAIN: other }).name, profile === 'nightly' ? NIGHTLY : 'stable');
    }
    assert.deepEqual(args.slice(-3), ['--check', '--seed', 'key-does-nothing'], profile);
    assert(!pageBuild('belfry', profile, '').includes('--seed'), profile);
  }
});

test('a first record adds its row to the records file and moves no other line', async () => {
  const text = await readFile('game/web/bytes-recorded.json', 'utf8'), row = { total: 1, grow: [], tierAllowance: { bytes: 1024, for: 'a reason' } };
  const added = appended(text, 'new-nightly', row);
  const kept = text.slice(0, text.lastIndexOf('\n  }') + '\n  }'.length);
  assert.equal(added, `${kept},\n  "new-nightly": {\n    "total": 1,\n    "grow": [],\n    "tierAllowance": {"bytes": 1024, "for": "a reason"}\n  }\n}\n`);
  // The seed: a writer that lays every row out again.
  assert.notEqual(JSON.stringify({ ...JSON.parse(text), 'new-nightly': row }, null, 2) + '\n', added);
});
