import assert from 'node:assert/strict';
import { cp, lstat, mkdir, mkdtemp, readFile, readdir, realpath, rm, statfs, symlink, writeFile } from 'node:fs/promises';
import { homedir, tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { test } from 'bun:test';
import { parseAst } from 'rolldown/parseAst';
import { importsAt } from './build-guards.mjs';
import * as builder from '../build.mjs';

async function fixture(check) {
  const root = await mkdtemp(join(tmpdir(), 'game-output-claim-'));
  const dist = join(root, 'dist');
  const source = await readFile('game/web/build.mjs', 'utf8');
  const build = async (args = [], mutate = text => text, destination = dist, env = {}) => {
    const module = join(root, 'build.mjs');
    await writeFile(module, importsAt(mutate(source), resolve('game/web/build.mjs')));
    const child = Bun.spawn([process.execPath, module, '--game', 'drift', ...args], {
      stdout: 'pipe', stderr: 'pipe',
      env: { ...process.env, GAME_WEB_DIST: destination, CARGO_BUILD_JOBS: '4', CARGO_PROFILE_DEV_DEBUG: '0', CARGO_INCREMENTAL: '0', ...env },
    });
    const watchdog = setTimeout(() => child.kill('SIGKILL'), 60_000);
    try {
      const [status, out, err] = await Promise.all([child.exited, new Response(child.stdout).text(), new Response(child.stderr).text()]);
      return { status, out, err };
    } finally { clearTimeout(watchdog); }
  };
  try { await check({ root, dist, build }); }
  finally { await rm(root, { recursive: true, force: true }); }
}
const passed = result => assert.equal(result.status, 0, result.err);
async function entries(root, at = '') {
  const found = [];
  for (const name of (await readdir(join(root, at))).sort()) {
    const path = join(at, name), info = await lstat(join(root, path));
    assert(!info.isSymbolicLink(), `${path} remains a link`);
    if (info.isDirectory()) found.push(...await entries(root, path));
    else { assert(info.isFile()); found.push(path); }
  }
  return found;
}
function withoutCleanup(source) {
  const start = source.indexOf('  await mkdir(dist,');
  const end = source.indexOf('  const sysroot =', start);
  assert(start >= 0 && end > start);
  const before = source.slice(start, end);
  const after = before.replaceAll('await rm(', 'await Promise.resolve(').replaceAll('await rmdir(', 'await Promise.resolve(');
  assert.notEqual(after, before);
  return source.slice(0, start) + after + source.slice(end);
}
function firstPublication(source) {
  const seam = "await rename(claim + '.next', claim);";
  assert(source.includes(seam));
  return source.replace(seam, `${seam} process.kill(process.pid, 'SIGKILL');`);
}
function interruptedPublication(source) {
  const payload = "JSON.stringify({ directory: Bun.hash(dist).toString(16), files: [], compressor }) + '\\n'";
  const line = source.split('\n').find(line => line.includes(payload));
  assert(line, 'the initial claim publication is present');
  return source.replace(line, line.replace(payload, "'{'") + "\n  process.kill(process.pid, 'SIGKILL');");
}

test('a new page under a directory link names the volume that would receive it', () => fixture(async ({ root, dist }) => {
  const alias = join(root, 'alias'), page = join(alias, 'new', 'page');
  await mkdir(dist);
  await symlink(dist, alias, 'dir');
  const checked = await realpath(dist);
  const low = async path => {
    await statfs(path);
    return { bavail: 7, bsize: 1024 ** 3 };
  };
  await assert.rejects(builder.assertFreeSpace(page, low), error => error.name === 'DiskCapacityError'
    && error.message.includes(page) && error.message.includes(checked) && error.message.includes('7 GiB'));
  assert.deepEqual(await readdir(dist), []);
}));

test('the page checks each output volume before it claims the delivery directory', () => fixture(async ({ root, dist, build }) => {
  const native = join(root, 'native'), work = join(root, 'work');
  const seeded = ['--seed', 'one-session'], content = ['--looks', 'game/fixtures/look-rows/content'];
  const schema = resolve('game/target/web-seeded-native');
  const env = { CARGO_TARGET_DIR: native, CARGO_BUILD_BUILD_DIR: work, EXACT_GAME_WEB_TOOLCHAIN: 'stable' };
  await mkdir(dist);
  await writeFile(join(dist, 'note'), 'keep');
  const capacity = low => source => source.replace('read = statfs',
    `read = async path => ({ bavail: path === ${JSON.stringify(low)} ? 49 : 60, bsize: 2 ** 28 })`);
  for (const [low, flags] of [
    [resolve('game/web/target'), ['--development']],
    [resolve('game/web/target'), ['--toolchain', 'stable']],
    [resolve(`game/target/web-${builder.NIGHTLY}`), ['--toolchain', builder.NIGHTLY]],
    [resolve('game/target'), content],
    [schema, seeded], [schema, [...seeded, ...content]],
    [native, [...seeded, ...content]], [work, seeded],
    [native, []], [work, []], [dist, []],
  ]) {
    const result = await build(flags, capacity(low), dist, env);
    assert.notEqual(result.status, 0);
    const error = result.err.split('\n').find(line => line.startsWith('DiskCapacityError:'));
    assert(error?.includes(low) && /12\.25 GiB.*15 GiB.*fix:.*volume/.test(error), result.err);
    assert.equal(await readFile(join(dist, 'note'), 'utf8'), 'keep');
  }
  for (const [unused, flags] of [[homedir(), []], [native, seeded]]) {
    const result = await build(flags, capacity(unused), dist, env);
    assert.match(result.err, /unclaimed delivery directory.*note/);
  }
}), 60_000);

test('a kill inside initial claim publication leaves a recoverable partial temporary file', () => fixture(async ({ dist, build }) => {
  const accept = async (mutate = source => source) => {
    await rm(dist, { recursive: true, force: true });
    const killed = await build([], source => interruptedPublication(mutate(source)));
    assert.notEqual(killed.status, 0);
    const unfinished = await entries(dist);
    assert.equal(unfinished.length, 1);
    assert.equal(await readFile(join(dist, unfinished[0]), 'utf8'), '{');
    const retry = await build([], mutate);
    assert.equal(retry.status, 0, `retry must accept interrupted publication: ${retry.err}`);
    assert.deepEqual(unfinished, ['bytes.json.next']);
    assert(!(await entries(dist)).includes('bytes.json.next'));
    // The mark names its directory by a digest: a delivery that is published carries no path of its author's machine.
    const mark = await readFile(join(dist, 'bytes.json'), 'utf8');
    assert.equal(JSON.parse(mark).directory, Bun.hash(await realpath(dist)).toString(16));
    assert(!mark.includes(await realpath(dist)), 'the mark spells its directory');
  };
  await accept();
  for (const [from, to] of [
    ["writeDisk(claim + '.next', JSON.stringify({ directory: Bun.hash(dist).toString(16),", 'writeDisk(claim, JSON.stringify({ directory: Bun.hash(dist).toString(16),'],
    ['!entries.length || pending ||', '!entries.length ||'],
  ]) await assert.rejects(accept(source => {
    assert(source.includes(from));
    return source.replace(from, to);
  }), /retry must accept interrupted publication/);
}), 600_000);

test('a publication leftover with a note, or one that is a directory or link, is unclaimed', () => fixture(async ({ root, dist, build }) => {
  await writeFile(join(root, 'outside.txt'), 'keep the target');
  for (const kind of ['note', 'directory', 'link']) {
    await mkdir(dist);
    const pending = join(dist, 'bytes.json.next');
    if (kind === 'note') {
      await writeFile(pending, '{');
      await writeFile(join(dist, 'notes.txt'), 'keep the note');
    } else if (kind === 'directory') await mkdir(pending);
    else await symlink(join(root, 'outside.txt'), pending);
    const result = await build();
    assert.notEqual(result.status, 0);
    assert.match(result.err, /unclaimed delivery directory/);
    if (kind === 'note') {
      assert.equal(await readFile(join(dist, 'notes.txt'), 'utf8'), 'keep the note');
      assert.equal(await readFile(pending, 'utf8'), '{');
    } else if (kind === 'directory') assert((await lstat(pending)).isDirectory());
    else assert((await lstat(pending)).isSymbolicLink());
    assert.equal(await readFile(join(root, 'outside.txt'), 'utf8'), 'keep the target');
    await rm(dist, { recursive: true });
  }
}), 600_000);

test('a copied delivery claims only its canonical directory and keeps a neighbouring note', () => fixture(async ({ root, dist, build }) => {
  passed(await build());
  const copied = join(root, 'another-checkout', 'dist');
  await cp(dist, copied, { recursive: true });
  const note = Buffer.from('keep these notes\nunchanged\n');
  await writeFile(join(copied, 'notes.txt'), note);
  const before = await entries(copied);
  const accept = async mutate => {
    const result = await build([], mutate, copied);
    assert.notEqual(result.status, 0, 'a copied claim must be refused');
    assert.match(result.err, /unclaimed delivery directory.*fix: choose an empty GAME_WEB_DIST or move these entries out/);
    assert.deepEqual(await entries(copied), before);
    assert.deepEqual(await readFile(join(copied, 'notes.txt')), note);
  };
  await accept();
  await assert.rejects(accept(source => {
    const named = "(mark?.directory === Bun.hash(dist).toString(16) || (mark && !('directory' in mark) && dist.startsWith(tree + sep))) &&";
    assert(source.includes(named));
    return source.replace(named, '');
  }), /a copied claim must be refused/);
}), 600_000);

function protectedPaths(judge) {
  const tree = '/trees/project', home = '/users/author';
  for (const directory of ['/', '/trees', tree, home]) {
    assert.throws(() => judge(directory, tree, home, false), error =>
      error.message.includes(directory) && /fix: choose a dedicated page output directory/.test(error.message), `${directory} must be protected`);
  }
  assert.throws(() => judge('/output', tree, home, true), /fix: choose a dedicated page output directory/);
  for (const directory of ['/trees/project/dist', '/trees/project-copy', '/users/author/output']) judge(directory, tree, home, false);
}
test('canonical roots, home, tree ancestors and git entries are never emptied', () => {
  assert.equal(typeof builder.assertOutputDirectory, 'function');
  protectedPaths(builder.assertOutputDirectory);
  for (const allowed of ['/', '/trees', '/trees/project', '/users/author', '/output']) {
    assert.throws(() => protectedPaths((directory, ...args) => {
      if (directory !== allowed) builder.assertOutputDirectory(directory, ...args);
    }), /Missing expected exception/);
  }
});

test('a git entry prevents cleanup through a directory link even with a matching mark', () => fixture(async ({ root, dist, build }) => {
  await mkdir(dist);
  const mark = JSON.stringify({ directory: Bun.hash(await realpath(dist)).toString(16), files: [], compressor: `Bun ${Bun.version} gzipSync and brotliCompressSync defaults` });
  const alias = join(root, 'alias');
  await symlink(dist, alias);
  const accept = async (mutate, destination = dist) => {
    const result = await build([], mutate, destination);
    assert.notEqual(result.status, 0, 'a git directory must be refused');
    assert(result.err.includes(await realpath(dist)), result.err);
    assert.match(result.err, /fix: choose a dedicated page output directory/);
    assert.deepEqual((await readdir(dist)).sort(), ['.git', 'bytes.json', 'notes.txt']);
    assert.equal(await readFile(join(dist, 'notes.txt'), 'utf8'), 'keep');
    assert.equal(await readFile(join(dist, 'bytes.json'), 'utf8'), mark);
  };
  for (const directory of [false, true]) {
    await writeFile(join(dist, 'bytes.json'), mark);
    await writeFile(join(dist, 'notes.txt'), 'keep');
    if (directory) await mkdir(join(dist, '.git'));
    else await writeFile(join(dist, '.git'), 'gitdir: elsewhere');
    await accept();
    await accept(undefined, alias);
    await rm(join(dist, '.git'), { recursive: true });
  }
  await writeFile(join(dist, '.git'), 'gitdir: elsewhere');
  await assert.rejects(accept(source => {
    const call = 'assertOutputDirectory(dist, tree, await realpath(homedir()), !!git);';
    assert(source.includes(call));
    return source.replace(call, '');
  }), /a git directory must be refused/);
}), 600_000);

// A build made before a claim named its directory left a mark with no directory. Inside the tree, where
// only this tree's page builds write, it is still that build's; anywhere else it claims nothing.
test("an older build's directory is claimed inside the tree and refused outside it", () => fixture(async ({ dist, build }) => {
  const older = JSON.stringify({ files: [], compressor: `Bun ${Bun.version} gzipSync and brotliCompressSync defaults` });
  await mkdir(dist, { recursive: true });
  await writeFile(join(dist, 'bytes.json'), older);
  await writeFile(join(dist, 'notes.txt'), 'kept');
  const refused = await build();
  assert.notEqual(refused.status, 0);
  assert.match(refused.err, /unclaimed delivery directory/);
  assert.equal(await readFile(join(dist, 'notes.txt'), 'utf8'), 'kept');
  const inside = resolve(`game/target/output-claim-older-${process.pid}`);
  try {
    await mkdir(inside, { recursive: true });
    await writeFile(join(inside, 'bytes.json'), older);
    await writeFile(join(inside, 'stale.mjs'), 'export {};\n');
    passed(await build([], undefined, inside));
    assert(!(await entries(inside)).includes('stale.mjs'), 'the older build\'s output is replaced');
    assert.equal(JSON.parse(await readFile(join(inside, 'bytes.json'), 'utf8')).directory, Bun.hash(await realpath(inside)).toString(16));
  } finally { await rm(inside, { recursive: true, force: true }); }
}), 600_000);

test('an ordinary page builds twice and keeps its canonical directory in the finished report', () => fixture(async ({ root, dist, build }) => {
  passed(await build());
  const before = await entries(dist), canonical = Bun.hash(await realpath(dist)).toString(16);
  assert.equal(JSON.parse(await readFile(join(dist, 'bytes.json'), 'utf8')).directory, canonical);
  const alias = join(root, 'alias');
  await symlink(dist, alias);
  passed(await build([], undefined, alias));
  assert.deepEqual(await entries(dist), before);
  assert.equal(JSON.parse(await readFile(join(dist, 'bytes.json'), 'utf8')).directory, canonical);
}), 600_000);

test('a page rebuilds after its compilation directories are removed', () => fixture(async ({ root, dist, build }) => {
  const cached = args => build(args, source => source
    .replace('`game/target/web-${toolchain.name}`', `${JSON.stringify(join(root, 'target'))} + '/web-' + toolchain.name`)
    .replace("'game/web/target'", JSON.stringify(join(root, 'page-target')))
    .replace("'game/target/web-outputs'", JSON.stringify(join(root, 'target/web-outputs'))));
  passed(await cached());
  const before = await entries(dist);
  passed(await cached(['--development']));
  assert((await lstat(join(root, 'target'))).isDirectory());
  assert((await lstat(join(root, 'page-target'))).isDirectory());
  await rm(join(root, 'target'), { recursive: true, force: true });
  await rm(join(root, 'page-target'), { recursive: true, force: true });
  passed(await cached());
  assert.deepEqual(await entries(dist), before);
}), 600_000);

test('development and delivery replace one another in either order', () => fixture(async ({ dist, build }) => {
  passed(await build(['--development']));
  const development = await entries(dist);
  passed(await build());
  const delivery = await entries(dist);
  assert(!delivery.includes('bridge-read.mjs') && !delivery.includes('ring/ring.mjs'));
  passed(await build(['--development']));
  assert.deepEqual(await entries(dist), development);
  passed(await build());
  assert.deepEqual(await entries(dist), delivery);
  passed(await build(['--development']));
  const seeded = await build([], withoutCleanup);
  assert.notEqual(seeded.status, 0, 'the missing cleanup seed must be refused');
  assert.match(seeded.err, /was not written by this build/);
}), 600_000);

test('the first published claim precedes any interrupted build outputs', () => fixture(async ({ dist, build }) => {
  const killed = await build([], firstPublication);
  assert.notEqual(killed.status, 0);
  assert.deepEqual(await entries(dist), ['bytes.json']);
  const mark = await readFile(join(dist, 'bytes.json'), 'utf8');
  assert(Array.isArray(JSON.parse(mark).files));
  assert.throws(() => parseAst(mark), 'the claim is JSON data, not executable script');
  passed(await build());
  const complete = await readFile(join(dist, 'bytes.json'), 'utf8');
  assert.throws(() => parseAst(complete));
}), 600_000);

test('an interrupted byte report keeps a readable directory claim', () => fixture(async ({ dist, build }) => {
  const killed = await build([], source => {
    const line = source.split('\n').find(line => line.includes('JSON.stringify(byteTable, null, 2)'));
    assert(line, 'the report write is present');
    return source.replace(line, line.replace("JSON.stringify(byteTable, null, 2) + '\\n'", "''") + "\n  process.kill(process.pid, 'SIGKILL');");
  });
  assert.notEqual(killed.status, 0);
  assert(Array.isArray(JSON.parse(await readFile(join(dist, 'bytes.json'), 'utf8')).files));
  passed(await build());
  assert(!(await entries(dist)).includes('bytes.json.next'));
}), 600_000);

test('one refusal lists every unclaimed entry up to twenty and removes nothing', () => fixture(async ({ root, dist, build }) => {
  await mkdir(dist);
  const names = ['notes.txt', '.hidden', 'bytes.json', 'folder', 'linked'];
  await writeFile(join(dist, 'notes.txt'), 'keep these notes');
  await writeFile(join(dist, '.hidden'), 'keep this too');
  await writeFile(join(dist, 'bytes.json'), '{"files":[]}');
  await mkdir(join(dist, 'folder'));
  await writeFile(join(root, 'target.txt'), 'keep the target');
  await symlink(join(root, 'target.txt'), join(dist, 'linked'));
  const refused = await build();
  assert.notEqual(refused.status, 0);
  const message = refused.err.split('\n').find(line => line.startsWith('AssertionError: unclaimed delivery directory'));
  assert(message, refused.err);
  for (const name of names) assert(message.includes(JSON.stringify(name)), message);
  assert.match(message, /fix: choose an empty GAME_WEB_DIST or move these entries out/);
  assert.deepEqual((await readdir(dist)).sort(), names.sort());
  assert.equal(await readFile(join(dist, 'notes.txt'), 'utf8'), 'keep these notes');
  assert.equal(await readFile(join(dist, 'bytes.json'), 'utf8'), '{"files":[]}');
  assert((await lstat(join(dist, 'linked'))).isSymbolicLink());
  for (let i = 0; i < 18; i++) await writeFile(join(dist, `entry-${String(i).padStart(2, '0')}`), 'keep');
  const capped = await build();
  assert.notEqual(capped.status, 0);
  const all = (await readdir(dist)).sort();
  const summary = capped.err.split('\n').find(line => line.startsWith('AssertionError: unclaimed delivery directory'));
  for (const name of all.slice(0, 20)) assert(summary?.includes(JSON.stringify(name)), capped.err);
  assert.match(summary, /3 more/);
  assert.equal(all.length, 23);
}), 600_000);

test('claimed retained scripts and directory and file links disappear without touching targets', () => fixture(async ({ root, dist, build }) => {
  passed(await build());
  const before = await entries(dist);
  await mkdir(join(root, 'outside'));
  await writeFile(join(root, 'outside/target.mjs'), "import '/tune/page.mjs';");
  await writeFile(join(dist, 'extra.mjs'), "import '/tune/page.mjs';");
  await mkdir(join(dist, 'stale'));
  await symlink(join(root, 'outside'), join(dist, 'directory'));
  await symlink(join(root, 'outside'), join(dist, 'stale/directory'));
  await symlink(join(root, 'outside/target.mjs'), join(dist, 'file.mjs'));
  passed(await build());
  assert.deepEqual(await entries(dist), before);
  assert.equal(await readFile(join(root, 'outside/target.mjs'), 'utf8'), "import '/tune/page.mjs';");
}), 600_000);
