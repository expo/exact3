import { assertBunVersion } from '../../../web/bun-pin.mjs';
assertBunVersion();
// The pinned test harness reports each test's source, including tests in nested modules.
import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { basename, dirname, extname, join, relative, resolve } from 'node:path';
import { execFileSync } from 'node:child_process';
import { tmpdir } from 'node:os';

const packageDir = process.cwd();
const tests = join(packageDir, 'tests');
const manifest = Bun.TOML.parse(readFileSync('Cargo.toml', 'utf8'));
const suite = process.argv[2];
const deps = dirname(suite);
const fine = basename(deps) === 'out';
const fingerprints = fine ? dirname(dirname(deps)) : join(deps, '..', '.fingerprint');
const library = manifest.package.name.replaceAll('-', '_');

function listing(exe) {
  const output = execFileSync(exe, ['--list', '-Z', 'unstable-options', '--format', 'json'], {
    encoding: 'utf8', env: { ...process.env, RUSTC_BOOTSTRAP: '1' },
  });
  return output.trim().split('\n').map(line => JSON.parse(line)).filter(row => row.type === 'test')
    .map(row => ({
      name: row.name, file: relative(tests, realpathSync(resolve(packageDir, '..', row.source_path))),
      location: [row.start_line, row.start_col],
    }));
}

// A dependency directory can contain several packages' targets of the same name and several
// builds of this package. Match the running suite's Cargo build before opening a sibling.
const prefix = manifest.package.name + '-';
const extension = extname(suite);
const suiteHash = basename(suite, extension).split('-').at(-1);
const stamp = path => JSON.parse(readFileSync(path, 'utf8'));
const build = stamp(fine
  ? join(fingerprints, suiteHash, 'fingerprint', 'test-integration-test-suite.json')
  : join(fingerprints, prefix + suiteHash, 'test-integration-test-suite.json'));
const candidates = fine ? readdirSync(fingerprints) : readdirSync(fingerprints).filter(name => name.startsWith(prefix));
function siblings(name, lib = false) {
  const kind = lib ? 'lib' : 'integration-test';
  const programs = [];
  for (const dir of candidates) {
    const path = fine
      ? join(fingerprints, dir, 'fingerprint', `test-${kind}-${name}.json`)
      : join(fingerprints, dir, `test-${kind}-${name}.json`);
    if (!existsSync(path)) continue;
    const other = stamp(path);
    const fields = ['rustc', 'profile', 'features', 'rustflags', 'config', 'compile_kind'];
    if (!fields.every(key => JSON.stringify(other[key]) === JSON.stringify(build[key]))) continue;
    const dependencies = build.deps.filter(dep => !lib || dep[1] !== library);
    if (JSON.stringify(dependencies) !== JSON.stringify(other.deps)) continue;
    const exe = fine
      ? join(fingerprints, dir, 'out', name + '-' + dir + extension)
      : join(deps, name + '-' + dir.slice(prefix.length) + extension);
    if (existsSync(exe)) programs.push(exe);
  }
  assert.equal(programs.length, 1, `build the development programs together with cargo test -p ${manifest.package.name} --tests to list ${name}`);
  return programs[0];
}

function sources(dir, root = dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return sources(path, root);
    if (extname(path) !== '.rs') return [];
    const file = relative(root, path);
    const hasTest = /^\s*#\[test\]/m.test(readFileSync(path, 'utf8'));
    return hasTest || dirname(file) === '.' || entry.name === 'main.rs' ? [[file, hasTest]] : [];
  });
}

const suiteSource = readFileSync('tests/suite.rs', 'utf8');
// Integration programs normally hold disjoint sources. Miri also runs the suite's lending laws.
const shared = manifest.package.name === 'exact-game-core' ? new Map([['lending.rs', 'miri']]) : new Map();

function missing(files, suiteRows, libraryRows, targets, source) {
  const bad = new Set();
  const registered = new Set(libraryRows.map(row => row.file));
  const modules = new Map();
  const declared = new Set();
  for (const [, path, name] of source.matchAll(/^#\[path = "([^"]+)"\]\s*mod (\w+);/gm)) {
    const file = relative(tests, realpathSync(join(tests, path)));
    if (declared.has(file)) bad.add(file);
    declared.add(file);
    modules.set(name, file);
    for (const root of [name + '.rs', name + '/main.rs']) {
      if (files.has(root) && file !== root) bad.add(root);
    }
  }
  const holders = new Map();
  function hold(file, program) {
    registered.add(file);
    if (!holders.has(file)) holders.set(file, new Set());
    holders.get(file).add(program);
  }
  for (const { name: program, file: root, rows } of [{ name: 'suite', file: 'suite.rs', rows: suiteRows }, ...targets]) {
    const roots = new Map();
    const cases = new Set();
    for (const { name, file, location } of rows) {
      hold(file, program);
      const [module, mode] = name.split('::');
      // The two rig fixtures each expand the same definitions once taped and once untaped.
      const rig = program === 'suite' && ['rig', 'rig_fixes'].includes(module) && file === `rig/${module}.rs`;
      const instance = rig && ['taped', 'untaped'].includes(mode) ? mode : '';
      const key = JSON.stringify([file, location, instance]);
      if (cases.has(key)) bad.add(file);
      cases.add(key);
      if (file === root) continue;
      if (roots.has(file) && roots.get(file) !== module) bad.add(file);
      roots.set(file, module);
      if (program === 'suite') {
        const parent = modules.get(module) ?? module + '.rs';
        if (dirname(file) === '.' && file !== parent) bad.add(parent);
        // A suite module can supply all its tests through child modules.
        if (files.get(parent) === false) hold(parent, program);
      }
    }
    if (!files.get(root) || !rows.some(row => row.file === root)) bad.add(root);
    if (program === 'suite') {
      for (const [module, file] of modules) {
        if (files.get(file) && roots.get(file) !== module) bad.add(file);
      }
    }
  }
  for (const file of files.keys()) {
    const programs = holders.get(file) ?? new Set();
    if (!registered.has(file)) bad.add(file);
    if (shared.has(file)) {
      if (programs.size !== 2 || !programs.has('suite') || !programs.has(shared.get(file))) bad.add(file);
    } else if (programs.size > 1) {
      bad.add(file);
    }
  }
  return [...bad].sort();
}

const files = new Map(sources(tests));
const suiteRows = listing(suite);
const libraryRows = listing(siblings(library, true));
const targets = manifest.test.filter(target => target.name !== 'suite').map(target => {
  const file = relative(tests, realpathSync(target.path));
  const exe = siblings(target.name);
  assert(statSync(exe).mtimeMs >= statSync(target.path).mtimeMs, `rebuild ${target.name} with cargo test -p ${manifest.package.name} --tests`);
  return { name: target.name, file, rows: listing(exe) };
});
const check = (f = files, s = suiteRows, t = targets, source = suiteSource) => missing(f, s, libraryRows, t, source);
assert.deepEqual(check(), [], 'register each source under its own module in its declared development program');

const [module, redirected, standalone] = {
  'exact-game-3d': ['light', 'glossy', 'models.rs'],
  'exact-game-core': ['before', 'cues', 'dense.rs'],
  'exact-game-post': ['declaration', 'linear', 'pictures.rs'],
  'exact-game-render-core': ['arena', 'asset_geometry', 'measure.rs'],
  'exact-game-scene': ['bundle', 'content_ceiling', 'spawn_measure.rs'],
  'exact-game-tiles': ['character', 'layer', 'allocations.rs'],
}[manifest.package.name];
const omitted = suiteRows.filter(row => !row.name.startsWith(module + '::'));
assert.deepEqual(check(files, omitted), [module + '.rs']);
const wrong = suiteRows.map(row => row.name.startsWith(redirected + '::') ? { ...row, file: module + '.rs' } : row);
assert.deepEqual(check(files, wrong), [module + '.rs', redirected + '.rs'].sort());
const duplicate = { name: module, file: module + '.rs', rows: suiteRows.filter(row => row.file === module + '.rs') };
assert.deepEqual(check(files, suiteRows, [...targets, duplicate]), [duplicate.file]);
const sameTarget = targets.find(target => target.file === standalone);
assert.deepEqual(check(files, suiteRows, [...targets, { ...sameTarget, name: 'second' }]), [standalone]);
if (manifest.package.name === 'exact-game-core') {
  const repeated = targets.map(target => {
    if (target.file !== 'miri.rs') return target;
    const extra = target.rows.filter(row => row.file === 'lending.rs')
      .map(row => ({ ...row, name: 'lending::extra::' + row.name.split('::').at(-1) }));
    return { ...target, rows: [...target.rows, ...extra] };
  });
  assert.deepEqual(check(files, suiteRows, repeated), ['lending.rs']);
  const redirectedSource = suiteSource.replace('path = "lending.rs"', 'path = "./cues.rs"');
  const cueCases = suiteRows.filter(row => row.name.startsWith('cues::'));
  const twice = suiteRows.filter(row => !row.name.startsWith('lending::')).concat(
    cueCases.map(row => ({ ...row, name: row.name.replace('cues::', 'lending::') })),
  );
  assert.deepEqual(check(files, twice, targets, redirectedSource), ['cues.rs', 'lending.rs']);
}
const fixture = mkdtempSync(join(tmpdir(), 'registration-'));
try {
  mkdirSync(join(fixture, 'nested'));
  const path = join(fixture, 'nested/lost.rs');
  writeFileSync(path, '#[test] // regression\nfn works() {}\n');
  const nested = new Map([...files, ...sources(fixture)]);
  const file = 'nested/lost.rs';
  const child = { name: module + '::child::works', file };
  assert.deepEqual(check(nested, [...suiteRows, child]), []);
  assert.deepEqual(check(nested), [file]);
} finally {
  rmSync(fixture, { recursive: true, force: true });
}
const undeclared = new Map(files).set('registered.rs', false).set('undeclared.rs', false);
assert.deepEqual(check(undeclared), ['registered.rs', 'undeclared.rs']);
assert.deepEqual(check(new Map(files).set(standalone, false)), [standalone]);
const emptied = targets.map(target => target.file === standalone ? { ...target, rows: [] } : target);
assert.deepEqual(check(files, suiteRows, emptied), [standalone]);
