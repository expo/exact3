import assert from 'node:assert/strict';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'bun:test';
import { acceptsReplay, expectedReplayCases, replayFailure } from '../../replay/scripts/wasm.mjs';
import { artifactPath, cargoArtifact } from '../../scripts/artifact.mjs';

test('Cargo artifact selection accepts exactly one target of the named kind', () => {
  const row = (path, name = 'drive', kind = 'example') => ({
    reason: 'compiler-artifact',
    target: { name, kind: [kind] },
    filenames: [path],
    executable: kind === 'example' && !path.endsWith('.wasm') ? path : null,
  });
  assert.equal(artifactPath([row('/tmp/other.wasm', 'other'), row('/tmp/drive.wasm')], {
    name: 'drive', kind: 'example', extension: 'wasm',
  }), '/tmp/drive.wasm');
  assert.throws(() => artifactPath([], { name: 'drive', kind: 'example', extension: 'wasm' }), /found 0/);
  assert.throws(() => artifactPath([row('/tmp/a/drive.wasm'), row('/tmp/b/drive.wasm')], {
    name: 'drive', kind: 'example', extension: 'wasm',
  }), /found 2/);
});

test('page Cargo sees only the selected toolchain, even under an ambient nightly', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'page-cargo-'));
  try {
    const row = { reason: 'compiler-artifact', target: { name: 'game', kind: ['cdylib'] }, filenames: ['game.wasm'] };
    await writeFile(join(dir, 'cargo'), `#!/bin/sh
test "$PWD" -ef "$PROJECT" || exit 2
echo "$RUSTUP_TOOLCHAIN" >> "$PROJECT/calls"
echo '${JSON.stringify(row)}'
`, { mode: 0o755 });
    const child = Bun.spawnSync([process.execPath, '-e', `
      import { pageWasm } from './game/scripts/artifact.mjs';
      import { toolchainEnv } from './game/web/build.mjs';
      for (const nightly of [false, true]) {
        const { wasm } = toolchainEnv({ nightly, name: 'nightly-selected' }, process.env);
        await pageWasm(['build'], 'game', null, wasm, false, process.env.PROJECT);
      }
    `], { env: { ...process.env, PATH: dir + ':' + process.env.PATH, PROJECT: dir, RUSTUP_TOOLCHAIN: 'nightly' } });
    assert.equal(child.exitCode, 0, child.stderr.toString());
    assert.equal(await readFile(join(dir, 'calls'), 'utf8'), '\nnightly-selected\n');
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test('several libraries come from one build, and each must occur exactly once', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'game artifact paths '));
  const libraries = ['planar', 'spatial'].map(name => ({ name, kind: 'lib', extension: 'rlib' }));
  const rows = libraries.map(({ name }) => ({
    reason: 'compiler-artifact', target: { name, kind: ['lib'] }, filenames: [join(dir, name + '.rlib')],
  }));
  const build = async messages => {
    await writeFile(join(dir, 'cargo'), '#!/bin/sh\necho build >> calls\ncat messages\n', { mode: 0o755 });
    await writeFile(join(dir, 'calls'), '');
    await writeFile(join(dir, 'messages'), messages.map(row => JSON.stringify(row)).join('\n'));
    const paths = await cargoArtifact(['build'], libraries, { cwd: dir, env: { PATH: dir + ':' + process.env.PATH } });
    assert.equal(await readFile(join(dir, 'calls'), 'utf8'), 'build\n');
    return paths;
  };
  try {
    assert.deepEqual(await build(rows.toReversed()), rows.flatMap(row => row.filenames));
    await assert.rejects(build(rows.slice(1)), /planar.*found 0/);
    await assert.rejects(build([...rows, rows[1]]), /spatial.*found 2/);
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test('the store limit checks open the example Cargo reports in each profile', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'store limit artifacts ')), wasm = join(dir, 'reported.wasm');
  const names = ['hash_limit', 'staging_limit', 'generation_limit', 'retirement_cost'];
  const exports = names.flatMap(name => [name.length, ...Buffer.from(name), 0, 0]);
  const row = { reason: 'compiler-artifact', target: { name: 'limits', kind: ['example'] }, filenames: [wasm] };
  const run = flags => Bun.spawnSync([process.execPath, 'game/store/tests/limits.mjs', ...flags], {
    env: { ...process.env, PATH: dir + ':' + process.env.PATH, ARTIFACT_ROW: JSON.stringify(row) },
  });
  try {
    // One empty function exported under each limit's name.
    await writeFile(wasm, Uint8Array.from([0, 97, 115, 109, 1, 0, 0, 0, 1, 4, 1, 96, 0, 0, 3, 2, 1, 0,
      7, exports.length + 1, names.length, ...exports, 10, 4, 1, 2, 0, 11]));
    await writeFile(join(dir, 'cargo'), `#!/bin/sh\nprintf '%s\\n' "$ARTIFACT_ROW"\n`, { mode: 0o755 });
    for (const flags of [[], ['--release']]) {
      const result = run(flags);
      assert.equal(result.exitCode, 0, result.stderr.toString());
      assert.deepEqual(result.stdout.toString().trim().split('\n'), names.slice(0, flags.length ? 3 : 4).map(name => 'PASS wasm32 ' + name));
    }
    row.target.name = 'other';
    const missing = run([]);
    assert.notEqual(missing.exitCode, 0);
    assert.match(missing.stderr.toString(), /limits.*found 0/);
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test('the text layout proof requires matching native, wasm and optimized wasm digests', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'text layout proof '));
  const bin = join(dir, 'bin'), digest = '0x0123456789abcdef';
  const command = (name, body) => writeFile(join(bin, name), `#!/bin/sh\nset -eu\n${body}\n`, { mode: 0o755 });
  const run = (overrides = {}) => Bun.spawnSync(['game/2d/scripts/two-architectures'], {
    env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, MODULE: join(dir, 'input.wasm'),
      NATIVE: digest + '\n', WASM: digest, OPTIMIZED: digest + '\n', FAIL: '', ...overrides },
  });
  try {
    await mkdir(bin);
    await command('cargo', `printf %b "$NATIVE"
if [ "$FAIL" = NATIVE ]; then exit 7; fi`);
    await command('bun', `case "$1" in
  */artifact.mjs) echo WASM > "$MODULE"; echo "$MODULE" ;;
  */optimizer.mjs) echo OPTIMIZED > "$3" ;;
  */layout-wasm.mjs)
    leg=$(cat "$2")
    case "$leg" in
      WASM) printf %b "$WASM" ;;
      OPTIMIZED) printf %b "$OPTIMIZED" ;;
      *) exit 2 ;;
    esac
    if [ "$FAIL" = "$leg" ]; then exit 7; fi ;;
  *) exit 2 ;;
esac`);

    const agreed = run();
    assert.equal(agreed.exitCode, 0, agreed.stderr.toString());
    assert.equal(agreed.stdout.toString(), digest + '\n');
    for (const bad of ['', 'bogus', digest.slice(2), digest.slice(0, -1), digest + '0',
      '0x0123456789abcdeF', '0x0123456789abcdeg', digest + '\\000', digest + '\nnoise', digest + '\n\n']) {
      const result = run({ NATIVE: bad, WASM: bad, OPTIMIZED: bad });
      assert.equal(result.exitCode, 1, `matching invalid digests passed: ${JSON.stringify(bad)}`);
      assert.equal(result.stdout.length, 0);
    }
    for (const leg of ['NATIVE', 'WASM', 'OPTIMIZED']) {
      assert.equal(run({ FAIL: leg }).exitCode, 7, `${leg} runner failure was lost`);
      const empty = run({ [leg]: '' });
      assert.equal(empty.exitCode, 1);
      assert.match(empty.stderr.toString(), new RegExp(`invalid ${leg.toLowerCase()}.*digest`));
    }
    for (const leg of ['WASM', 'OPTIMIZED']) {
      const different = run({ [leg]: '0x0123456789abcdee' });
      assert.equal(different.exitCode, 1);
      assert.match(different.stderr.toString(), /text layout differs/);
    }
    await command('tr', 'head -n 1\nexit 7');
    assert.notEqual(run({ NATIVE: digest + '\nnoise' }).exitCode, 0, 'a failed filter hid extra output');
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test('seed selectors inherited from Object.prototype are refused before a run', async () => {
  for (const selector of ['toString', 'constructor']) {
    const child = Bun.spawn([process.execPath, 'game/web/tests/seeds.mjs', selector], { stdout: 'pipe', stderr: 'pipe' });
    const [status, stderr] = await Promise.all([child.exited, new Response(child.stderr).text()]);
    assert.notEqual(status, 0, `${selector} ran no seed and passed`);
    assert.match(stderr, /unknown seed selector/, `${selector} was not refused as an unknown selector`);
  }
});

test('the replay wasm gate reads one malformed count and reports how to update it', async () => {
  const expected = expectedReplayCases(await readFile('game/replay/tests/malformed.rs', 'utf8'));
  const valid = { rows: Array.from({ length: expected }, () => ({ code: 901, expected: 901 })), kept: true, limits: [10, 5, 0], start: 958 };
  assert(acceptsReplay(valid, expected));
  assert(!acceptsReplay({ ...valid, rows: [] }, expected), 'empty malformed suite passed');
  assert(!acceptsReplay({ ...valid, limits: [0, 0, 0] }, expected), 'premature budget refusals passed');
  assert.equal(replayFailure({ ...valid, rows: [...valid.rows, valid.rows[0]] }, expected), `malformed capsule case count: found ${expected + 1}, expected ${expected}; update MALFORMED_CASES in game/replay/tests/malformed.rs when adding a case`);
});
