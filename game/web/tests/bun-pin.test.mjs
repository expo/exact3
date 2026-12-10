// Every command Bun starts first imports the guard itself. A shell or Cargo launcher can
// act before starting Bun, and a bunfig preload runs before an entry; neither is covered.
// The census asserts that game/ and gpu/ have no bunfig.toml. Each command is also run
// with a version-only older stand-in. `bun test game/web/tests/bun-pin.test.mjs`.
import assert from 'node:assert/strict';
import { afterAll, describe, test } from 'bun:test';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';

const ROOT = resolve(import.meta.dir, '../../..');
const PIN = /^bun@(.+)$/.exec(JSON.parse(readFileSync(join(ROOT, 'package.json'), 'utf8')).packageManager)[1];
const scratch = mkdtempSync(join(tmpdir(), 'bun-pin-'));
afterAll(() => rmSync(scratch, { recursive: true, force: true }));
const preload = join(scratch, 'stand-in.mjs'), bin = join(scratch, 'bin');
writeFileSync(preload, "Object.defineProperty(process.versions, 'bun', { value: process.env.DOOR_VERSION });\n");
mkdirSync(bin);
let runs = 0;
function door(args, { version = '0.1.0', cwd = ROOT, env = {} } = {}) {
  const id = runs++, home = join(scratch, `home-${id}`), temp = join(scratch, `temp-${id}`);
  mkdirSync(home); mkdirSync(temp);
  const command = args[0] === 'bun' ? [process.execPath, ...args.slice(1)] : args;
  const options = { cwd, stdout: 'pipe', stderr: 'pipe', timeout: 60000, env: { ...process.env, HOME: home, TMPDIR: temp, TMP: temp, TEMP: temp, BUN_RUNTIME_TRANSPILER_CACHE_PATH: '0', WS_NO_BUFFER_UTIL: '1', BUN_OPTIONS: `--preload ${preload}`, DOOR_VERSION: version, ...env } };
  const child = Bun.spawnSync(command, options);
  return { status: child.exitCode, err: child.stderr.toString() };
}
const REFUSAL = new RegExp(`Bun 0\\.1\\.0 is older than the pinned Bun ${PIN.replaceAll('.', '\\.')}`);
function refused(result, what) {
  assert.notEqual(result.status, 0, `${what} ran under an older Bun`);
  assert.match(result.err, REFUSAL, `${what} names both Buns`);
}

function filesUnder(root, accept) {
  const result = Bun.spawnSync(['git', '-c', 'core.excludesFile=', 'ls-files', '--cached', '--others', '--exclude-standard', '-z'], { cwd: root, stdout: 'pipe', stderr: 'pipe' });
  assert.equal(result.exitCode, 0, result.stderr.toString());
  return result.stdout.toString().split('\0').filter(Boolean)
    .filter(file => accept(file.split('/').at(-1), join(root, file)))
    .map(file => join(root, file));
}
const relative = (root, file) => file.slice(root.length + 1);
const modulesUnder = root => filesUnder(root, name => name.endsWith('.mjs')).map(file => relative(root, file)).filter(file => file.startsWith('game/') || file.startsWith('gpu/'));
const allMjs = modulesUnder(ROOT);
const common = (a, b) => {
  const left = a.split('/'), right = b.split('/');
  let n = 0;
  while (left[n] === right[n]) n++;
  return n;
};
function resolveCommand(source, written, root = ROOT, modules = allMjs) {
  written = written.replaceAll('\\/', '/').replace(/^\.\//, '');
  if (written.includes('\\.')) return null;
  for (const candidate of [written, relative(root, resolve(dirname(join(root, source)), written))]) if (modules.includes(candidate)) return candidate;
  const suffix = written.replace(/^.*\$(?:\{)?\w+(?:\})?\//, '').replace(/^(?:\.\.\/)+/, '');
  const candidates = modules.filter(file => file.endsWith('/' + suffix) || file === suffix)
    .sort((a, b) => common(source, b) - common(source, a) || a.localeCompare(b));
  if (candidates.length) return candidates[0];
  assert(!/^(?:game|gpu)\//.test(written), `${source} runs ${written}, which names no .mjs under game/ or gpu/`);
  return null;
}
function commandsIn(source, kind, text, root = ROOT, modules = allMjs, origins) {
  text ??= readFileSync(join(root, source), 'utf8');
  const found = [];
  const add = (written, at = 0) => {
    const resolved = resolveCommand(source, written, root, modules);
    if (resolved) {
      found.push(resolved);
      origins?.push({ command: resolved, launcher: source, line: text.slice(0, at).split('\n').length });
    }
  };
  const code = kind === 'script' ? text.split('\n').map(line => /^\s*(?:#|\/\/)/.test(line) ? '' : line).join('\n') : text;
  for (const match of code.matchAll(/\bbun\s+(?!test\b|-e\b)(?:run\s+)?([^\s`'";|&()]+\.mjs)\b/g)) add(match[1], match.index);
  if (kind === 'script') {
    if (/\.(?:mjs|js)$/.test(source)) {
      for (const match of code.matchAll(/\[\s*(?:['"]bun['"]|process\.execPath)\s*,\s*['"]([^'"]+\.mjs)['"]/g)) add(match[1], match.index);
      for (const match of code.matchAll(/\[\s*(?:['"]bun['"]|process\.execPath)\s*,\s*join\(import\.meta\.dir,\s*['"]([^'"]+\.mjs)['"]\)/g)) add(match[1], match.index);
      const self = code.match(/\[\s*(?:['"]bun['"]|process\.execPath)\s*,\s*import\.meta\.path/);
      if (modules.includes(source) && self) { found.push(source); origins?.push({ command: source, launcher: source, line: code.slice(0, self.index).split('\n').length }); }
    } else {
      for (const match of code.matchAll(/\bbun\s+(?!test\b|-e\b)(?:run\s+)?(?:"([^"\n]*\.mjs)"|([^\s`'";|&()]+\.mjs))/g)) add(match[1] ?? match[2], match.index);
    }
  }
  if (modules.includes(source) && /^#!\/usr\/bin\/env bun\b/m.test(text)) { found.push(source); origins?.push({ command: source, launcher: source, line: 1 }); }
  for (const match of text.matchAll(/Command::new\(['"]bun['"]\)[\s\S]{0,400}?\.arg\([\s\S]{0,120}?['"]([^'"]+\.mjs)['"]/g)) add(match[1], match.index);
  for (const match of text.matchAll(/Command::new\(['"]bun['"]\)[\s\S]{0,400}?\.args\(\s*\[[\s\S]{0,200}?['"]([^'"]+\.mjs)['"]/g)) add(match[1], match.index);
  return [...new Set(found)];
}
function commandDiscovery(root = ROOT, { scanLaunchers = true } = {}) {
  const modules = root === ROOT ? allMjs : modulesUnder(root);
  const origins = [];
  const launchers = scanLaunchers ? filesUnder(root, (name, file) => !file.endsWith('/game/web/tests/bun-pin.test.mjs') && (/\.(?:mjs|js|sh|rs|toml|json)$/.test(name) || file.endsWith('/game/GUIDE.md') || name === 'README.md' || readFileSync(file, 'utf8').startsWith('#!'))).map(file => relative(root, file)) : [];
  const imported = new Set(modules.flatMap(source => {
    const text = readFileSync(join(root, source), 'utf8'), found = [];
    for (const match of text.matchAll(/(?:\bfrom\s*|\bimport\s*\(?)['"]([^'"]+\.mjs)['"]/g)) {
      const resolved = resolveCommand(source, match[1], root, modules); if (resolved) found.push(resolved);
    }
    return found;
  }));
  const unimported = modules.filter(file => {
    if (file.endsWith('.test.mjs') || ['page.mjs', 'worker.mjs', 'worklet.mjs'].includes(file.split('/').at(-1)) || ['game/dev/panel.mjs', 'game/dev/web-worker.mjs'].includes(file) || imported.has(file)) return false;
    if (!file.includes('/tests/')) return true;
    const source = readFileSync(join(root, file), 'utf8');
    return /\b(?:Bun\.)?spawn(?:Sync)?\(|\bexecFileSync\(|from ['"]node:child_process['"]/.test(source)
      || /\bcargoArtifact\(/.test(scanner.transformSync(source));
  });
  const commands = [...new Set([
    ...launchers.flatMap(file => commandsIn(file, /\.(?:mjs|js|sh)$/.test(file) || readFileSync(join(root, file), 'utf8').startsWith('#!') ? 'script' : 'launcher', undefined, root, modules, origins)),
    ...unimported,
  ])].sort();
  return { commands, origins };
}
const commandedDoors = (root = ROOT, options) => commandDiscovery(root, options).commands;
const scanner = new Bun.Transpiler({ loader: 'js' });
// An import with attributes (`with { type: 'text' }`) or of a later phase names a module and does not
// evaluate it: the scanner reports it as any other, so the declaration's own text is read for either.
function evaluated(source, path) {
  const quoted = `(['"])${path.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}\\1`;
  return !new RegExp(`${quoted}\\s*(?:with|assert)\\b`).test(source)
    && !new RegExp(`\\bimport\\s+(?:defer\\s*\\*\\s*as\\s+[\\w$]+|source\\s+[\\w$]+)\\s+from\\s*${quoted}`).test(source);
}
function firstImport(file) {
  const source = readFileSync(file, 'utf8').replace(/^#![^\n]*\n/, '\n');
  const path = scanner.scanImports(source).find(found => found.kind === 'import-statement')?.path;
  return path !== undefined && evaluated(source, path) ? path : undefined;
}
function guardFirstPath(file, guard = join(ROOT, 'game/web/bun-pin.mjs')) {
  const written = firstImport(file);
  return written !== undefined && resolve(dirname(file), written) === guard;
}
const guardFirst = (file, root = ROOT) => guardFirstPath(join(root, file), join(root, 'game/web/bun-pin.mjs'));
function initRepository(root) {
  const result = Bun.spawnSync(['git', 'init', '--quiet'], { cwd: root, stdout: 'pipe', stderr: 'pipe' });
  assert.equal(result.exitCode, 0, result.stderr.toString());
}
function missingGuardMessage(missing, origins = []) {
  const launched = missing.flatMap(command => origins.filter(origin => origin.command === command)
    .map(origin => `${origin.launcher}:${origin.line}`));
  const where = [...new Set(launched)];
  return `Bun command entries ${missing.join(', ')}${where.length ? `, started by ${where.join(', ')}` : ''}, must import game/web/bun-pin.mjs itself first; fix: move that guard import before every other import.`;
}

test('Rust, shell and package launch forms enter the census', () => {
  const fixtures = [
    ['fixture.rs', 'launcher', 'Command::new("bun").arg("game/scenario/tests/wasm_drive.mjs")', 'game/scenario/tests/wasm_drive.mjs'],
    ['fixture.sh', 'script', 'bun game/store/tests/limits.mjs', 'game/store/tests/limits.mjs'],
    ['package.json', 'launcher', '{"scripts":{"check":"bun game/trials/compare/browser/profiles.mjs"}}', 'game/trials/compare/browser/profiles.mjs'],
  ];
  for (const [source, kind, text, expected] of fixtures) assert.deepEqual(commandsIn(source, kind, text), [expected]);
});

test('temporary Rust, shell and package launchers alone enter discovery and the refusal check', () => {
  const forms = [
    ['rust', 'launcher.rs', 'Command::new("bun").args(["run", "game/commands/rust.mjs"]);\n'],
    ['shell', 'launcher.sh', 'bun run game/commands/shell.mjs\n'],
    ['package', 'package.json', '{"scripts":{"check":"bun run game/commands/package.mjs"}}\n'],
  ];
  for (const [name, launcher, text] of forms) {
    const fixture = join(scratch, `discovery-${name}`), command = `game/commands/${name}.mjs`;
    mkdirSync(join(fixture, 'game', 'commands'), { recursive: true });
    mkdirSync(join(fixture, 'game', 'importers', name), { recursive: true });
    writeFileSync(join(fixture, command), 'console.log("work");\n');
    writeFileSync(join(fixture, 'game', 'importers', name, 'page.mjs'), `import '../../commands/${name}.mjs';\n`);
    initRepository(fixture);
    assert(!commandedDoors(fixture).includes(command), `${command} is absent before its launcher exists`);
    writeFileSync(join(fixture, launcher), text);
    assert(!commandedDoors(fixture, { scanLaunchers: false }).includes(command), 'the removed-launcher-scanning seed loses the command');
    assert(commandedDoors(fixture).includes(command), `${command} enters through ${launcher}`);
    assert.throws(() => refused(door(['bun', command], { cwd: fixture }), command), /ran under an older Bun/);
  }
});

test('a commented cargoArtifact call does not make a test file a command', () => {
  const fixture = join(scratch, 'commented-cargo-artifact');
  mkdirSync(join(fixture, 'game', 'tests'), { recursive: true });
  writeFileSync(join(fixture, 'game', 'tests', 'notes.mjs'), '// cargoArtifact([\'build\'], selection);\nexport const note = true;\n');
  initRepository(fixture);
  assert(!commandedDoors(fixture).includes('game/tests/notes.mjs'));
});

test('the guide and READMEs restore their three documented commands', () => {
  const commands = new Set(commandedDoors());
  for (const command of ['game/web/tests/deadlines.test.mjs', 'gpu/web/tests/qualification.mjs', 'gpu/ring/tests/wasm-bytes.mjs']) {
    assert(commands.has(command), `${command} enters from its documentation`);
  }
});

test('every declared or launched Bun command imports the shared guard first', () => {
  const { commands, origins } = commandDiscovery();
  const missing = commands.filter(file => !guardFirst(file));
  console.log(JSON.stringify({ bunCommandCount: commands.length, commands }));
  assert.deepEqual(missing, [], missingGuardMessage(missing, origins));
  const bunfigs = filesUnder(ROOT, name => name === 'bunfig.toml').map(file => relative(ROOT, file))
    .filter(file => file.startsWith('game/') || file.startsWith('gpu/'));
  assert.deepEqual(bunfigs, [], `a bunfig preload runs before a command entry: ${bunfigs.join(', ')}`);
});

test('comments, strings, dynamic imports, wrappers, unevaluated and absent imports are not the guard', () => {
  const fixture = join(scratch, 'source-seeds'), entries = join(fixture, 'game', 'commands');
  mkdirSync(entries, { recursive: true });
  mkdirSync(join(fixture, 'game', 'web'), { recursive: true });
  writeFileSync(join(fixture, 'game', 'web', 'wrapper.mjs'), "export * from './bun-pin.mjs';\n");
  const seeds = {
    comment: "// import '../web/bun-pin.mjs';\nconsole.log('work');\n",
    string: "const claimed = \"import '../web/bun-pin.mjs'\";\n",
    dynamic: "await import('../web/bun-pin.mjs');\nimport 'node:fs';\n",
    wrapper: "import '../web/wrapper.mjs';\n",
    text: "import guard from '../web/bun-pin.mjs' with { type: 'text' };\nconsole.log(guard);\n",
    asserted: "import guard from '../web/bun-pin.mjs' assert { type: 'text' };\nconsole.log(guard);\n",
    deferred: "import defer * as guard from '../web/bun-pin.mjs';\nconsole.log('work');\n",
    absent: "console.log('work');\n",
  };
  for (const [name, source] of Object.entries(seeds)) {
    const command = `game/commands/${name}.mjs`;
    writeFileSync(join(fixture, command), source);
    assert(!guardFirst(command, fixture), `${name} is not a direct first import of the guard`);
  }
  writeFileSync(join(entries, 'kept.mjs'), "import '../web/bun-pin.mjs';\n");
  assert(guardFirst('game/commands/kept.mjs', fixture), 'the direct first import is accepted');
  writeFileSync(join(entries, 'later.mjs'), "import '../web/bun-pin.mjs';\nimport source from './note.txt' with { type: 'text' };\nconsole.log(source);\n");
  assert(guardFirst('game/commands/later.mjs', fixture), 'a later import with attributes does not refuse a guarded command');
});

test('an external launcher failure names its file, line and one-statement fix', () => {
  const fixture = join(scratch, 'external-launcher');
  mkdirSync(join(fixture, 'game', 'web'), { recursive: true });
  mkdirSync(join(fixture, 'tools'), { recursive: true });
  writeFileSync(join(fixture, 'game', 'web', 'pages.mjs'), 'console.log("work");\n');
  writeFileSync(join(fixture, 'tools', 'probe.sh'), '\nbun game/web/pages.mjs\n');
  initRepository(fixture);
  const { commands, origins } = commandDiscovery(fixture), missing = commands.filter(file => !guardFirst(file, fixture));
  const message = missingGuardMessage(missing, origins);
  assert.match(message, /Bun command entries game\/web\/pages\.mjs/);
  assert.match(message, /tools\/probe\.sh:2/);
  assert.match(message, /fix: move that guard import before every other import\.$/);
});

test('a launcher in an ignored directory adds no command', () => {
  const fixture = join(scratch, 'ignored-launcher');
  const command = 'game/web/tests/library.test.mjs';
  mkdirSync(join(fixture, 'game', 'web', 'tests'), { recursive: true });
  mkdirSync(join(fixture, 'ignored'), { recursive: true });
  writeFileSync(join(fixture, '.gitignore'), 'ignored/\n');
  writeFileSync(join(fixture, command), 'export const library = true;\n');
  writeFileSync(join(fixture, 'ignored', 'README.md'), `bun ${command}\n`);
  initRepository(fixture);
  assert(!commandedDoors(fixture).includes(command), 'an ignored launcher does not enter discovery');
});

test("machine excludes do not hide a repository's untracked command", () => {
  const fixture = join(scratch, 'machine-excludes');
  const command = 'game/commands/untracked.mjs';
  mkdirSync(join(fixture, 'game', 'commands'), { recursive: true });
  writeFileSync(join(fixture, command), 'console.log("work");\n');
  const excludes = join(scratch, 'machine-excludes-file');
  writeFileSync(excludes, 'untracked.mjs\n');
  initRepository(fixture);
  const configured = Bun.spawnSync(['git', 'config', 'core.excludesFile', excludes], { cwd: fixture, stdout: 'pipe', stderr: 'pipe' });
  assert.equal(configured.exitCode, 0, configured.stderr.toString());
  assert(commandedDoors(fixture).includes(command), 'a machine-only exclude cannot remove the command');
});

test('every bare Bun starter and printed command names an entry held by the census', () => {
  const commands = new Set(commandedDoors());
  for (const file of ['game/fixtures/plant-life/scripts/art', 'game/fixtures/plant-life/art/art.mjs', 'gpu/device/src/javascript.rs', 'gpu/device/src/bin/frames.rs', 'game/web/build.mjs']) {
    const kind = file.endsWith('.mjs') || file.endsWith('/art') ? 'script' : 'launcher';
    assert(commandsIn(file, kind).some(command => commands.has(command)), `${file} starts no held command`);
  }
});

test('a Bun child names the executable running its parent', () => {
  const source = readFileSync(join(ROOT, 'game/fixtures/plant-life/art/pin.mjs'), 'utf8');
  assert.match(source, /Bun\.spawnSync\(\[process\.execPath,/);
  assert.doesNotMatch(source, /Bun\.spawnSync\(\[['"]bun['"],/);
  const bare = allMjs.filter(file => file !== 'game/web/tests/bun-pin.test.mjs' && file !== 'game/fixtures/lantern-field/web/build.mjs')
    .flatMap(file => readFileSync(join(ROOT, file), 'utf8').split('\n').flatMap((line, i) => line.includes("['bun',") || line.includes('["bun",') ? [`${file}:${i + 1}`] : []));
  assert.deepEqual(bare, [], `bare Bun child executables: ${bare.join(', ')}`);
});
// A copy of a door with its relative imports made absolute, so a mutation runs from the scratch directory.
function copied(file, edit) {
  const from = join(ROOT, file), text = readFileSync(from, 'utf8').replace(/from '(\.\.?\/[^']+)'/g, (_, path) => `from '${resolve(dirname(from), path)}'`);
  const seeded = edit(text);
  assert.notEqual(seeded, text, `the seed changes ${file}`);
  const to = join(scratch, `seed-${runs}-${file.replaceAll('/', '-')}`); writeFileSync(to, seeded);
  return to;
}

describe('every command refuses the older stand-in at its guard', () => {
  for (const file of commandedDoors()) test(file, () => refused(door(['bun', file]), file), 60000);
});

test('a pinned parent starts its child with the pinned executable even when an older stand-in is first on PATH', () => {
  const fake = join(bin, 'bun'), log = join(scratch, 'mixed-bun.log'), out = join(scratch, 'mixed-art');
  writeFileSync(fake, '#!/bin/sh\nprintf "older stand-in ran\\n" >> "$MIXED_LOG"\nexit 71\n'); chmodSync(fake, 0o755); writeFileSync(log, '');
  const env = { ...process.env, PATH: `${bin}:${process.env.PATH}`, MIXED_LOG: log };
  delete env.BUN_OPTIONS;
  const run = Bun.spawnSync([process.execPath, join(ROOT, 'game/fixtures/plant-life/art/pin.mjs'), out], { cwd: ROOT, stdout: 'pipe', stderr: 'pipe', env, timeout: 60000 });
  assert.equal(run.exitCode, 0, run.stderr.toString());
  assert.equal(readFileSync(log, 'utf8'), '', 'the older Bun on PATH did not run');
  assert(existsSync(join(out, 'meadow.glb')), 'the pinned child wrote the art');

  const seeded = copied('game/fixtures/plant-life/art/pin.mjs', text => text.replace('[process.execPath,', "['bun',"));
  const seededOut = join(scratch, 'mixed-seeded');
  const refusedRun = Bun.spawnSync([process.execPath, seeded, seededOut], { cwd: ROOT, stdout: 'pipe', stderr: 'pipe', env, timeout: 60000 });
  assert.notEqual(refusedRun.exitCode, 0, 'the bare-bun seed unexpectedly passed');
  assert.match(readFileSync(log, 'utf8'), /older stand-in ran/, 'the mixed-executable check refuses a bare Bun child');
});

describe('the pin is a minimum', () => {
  test('the pin and a newer Bun pass the guard and reach the door\'s own refusal', async () => {
    const { assertBunVersion } = await import('../bun-pin.mjs');
    for (const running of [PIN, '1.4.10', '1.5.0', '2.0.0']) assert.doesNotThrow(() => assertBunVersion(running, 'bun@1.4.2'), running);
    for (const running of ['1.4.1', '1.3.12', '0.9.9']) assert.throws(() => assertBunVersion(running, 'bun@1.4.2'), /is older than the pinned Bun 1\.4\.2/, running);
    assert.throws(() => assertBunVersion('1.4.2', 'npm@10.0.0'), /is not a Bun version; fix: write bun@/);
    for (const version of [PIN, '99.0.0']) {
      const result = door(['bun', 'game/web/build.mjs', '--game', 'no-such-game'], { version });
      assert.notEqual(result.status, 0);
      assert.doesNotMatch(result.err, /older than the pinned/, version);
      assert.match(result.err, /unknown game "no-such-game"/, `${version} reaches the build`);
    }
  });
  test('the remedy gives a rerun when installed and the guide when absent', async () => {
    const { assertBunVersion } = await import('../bun-pin.mjs');
    const home = join(scratch, 'home with space'), executable = join(home, `.bun-${PIN}`, 'bin', 'bun'), remedyLog = join(scratch, 'remedy.log');
    mkdirSync(dirname(executable), { recursive: true }); writeFileSync(executable, '#!/bin/sh\nprintf "%s\\n" "$@" > "$REMEDY_LOG"\n'); chmodSync(executable, 0o755);
    let message = '';
    try { assertBunVersion('0.1.0', `bun@${PIN}`, { home, argv: ['door.mjs', 'two words'] }); } catch (error) { message = error.message; }
    assert.match(message, /fix: run "\$HOME\/\.bun-[^/]+\/bin\/bun" 'door\.mjs' 'two words'/);
    const command = /fix: run (.*)$/.exec(message)[1];
    const rerun = Bun.spawnSync(['sh', '-c', command], { env: { ...process.env, HOME: home, REMEDY_LOG: remedyLog }, stderr: 'pipe' });
    assert.equal(rerun.exitCode, 0, rerun.stderr.toString());
    assert.equal(readFileSync(remedyLog, 'utf8'), 'door.mjs\ntwo words\n');
    rmSync(home, { recursive: true, force: true });
    assert.throws(() => assertBunVersion('0.1.0', `bun@${PIN}`, { home, argv: ['door.mjs'] }), /game\/GUIDE\.md.*Pinned Bun.*run this command again/);
  });
});

function orderEntry(name, source) {
  const file = join(scratch, `order-${name}.mjs`);
  writeFileSync(file, source);
  return file;
}
function heldBeforeBody(file, marker, what) {
  rmSync(marker, { force: true });
  refused(door(['bun', file]), what);
  assert(!existsSync(marker), `${what} reached work after its guard`);
}

test('the first guard import stops a later writing import, and reversed imports are refused', () => {
  const marker = join(scratch, 'import-write'), helper = orderEntry('write-helper', `await Bun.write(${JSON.stringify(marker)}, 'written');\n`);
  const kept = orderEntry('write-kept', `import ${JSON.stringify(join(ROOT, 'game/web/bun-pin.mjs'))};\nimport ${JSON.stringify(helper)};\n`);
  heldBeforeBody(kept, marker, 'the guarded writing import');

  const seeded = orderEntry('write-seeded', `import ${JSON.stringify(helper)};\nimport ${JSON.stringify(join(ROOT, 'game/web/bun-pin.mjs'))};\n`);
  refused(door(['bun', seeded]), 'the reversed writing import');
  assert(existsSync(marker), 'the reversed writing import leaves its file');
  assert(!guardFirstPath(seeded), 'the first-half check refuses the reversed writing import');
});

test('the first guard import stops a later spawning import, and reversed imports are refused', () => {
  const marker = join(scratch, 'import-spawn'), helper = orderEntry('spawn-helper', `Bun.spawnSync(['sh', '-c', 'printf spawned > "$ORDER_MARKER"'], { env: { ...process.env, ORDER_MARKER: ${JSON.stringify(marker)} } });\n`);
  const kept = orderEntry('spawn-kept', `import ${JSON.stringify(join(ROOT, 'game/web/bun-pin.mjs'))};\nimport ${JSON.stringify(helper)};\n`);
  heldBeforeBody(kept, marker, 'the guarded spawning import');

  const seeded = orderEntry('spawn-seeded', `import ${JSON.stringify(helper)};\nimport ${JSON.stringify(join(ROOT, 'game/web/bun-pin.mjs'))};\n`);
  refused(door(['bun', seeded]), 'the reversed spawning import');
  assert(existsSync(marker), 'the reversed spawning import leaves its child file');
  assert(!guardFirstPath(seeded), 'the first-half check refuses the reversed spawning import');
});

test('the guard evaluates before an entry body that calls it explicitly later', () => {
  const marker = join(scratch, 'body-write'), guard = JSON.stringify(join(ROOT, 'game/web/bun-pin.mjs'));
  const kept = orderEntry('body-kept', `import { assertBunVersion } from ${guard};\nawait Bun.write(${JSON.stringify(marker)}, 'written');\nassertBunVersion();\n`);
  heldBeforeBody(kept, marker, 'the guarded entry body');

  const passive = orderEntry('passive-guard', `export function assertBunVersion() { throw Error('Bun 0.1.0 is older than the pinned Bun ${PIN}'); }\n`);
  const seeded = orderEntry('body-seeded', `import { assertBunVersion } from ${JSON.stringify(passive)};\nawait Bun.write(${JSON.stringify(marker)}, 'written');\nassertBunVersion();\n`);
  refused(door(['bun', seeded]), 'the passive explicit guard');
  assert(existsSync(marker), 'the passive explicit guard leaves its file');
  assert(!guardFirstPath(seeded), 'the first-half check refuses the passive guard');
});
