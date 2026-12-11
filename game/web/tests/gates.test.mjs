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

test('the cells architecture gate refuses an empty run and the measure gate propagates its runner', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'game cells gate '));
  const command = async (name, body) => writeFile(join(dir, name), `#!/bin/sh\n${body}`, { mode: 0o755 });
  const scripts = join(dir, 'game/trials/cells/scripts'), target = join(dir, 'target');
  const runGate = async (source, native, wasm) => {
    await writeFile(join(scripts, 'two-architectures'), source, { mode: 0o755 });
    const child = Bun.spawn(['sh', join(scripts, 'two-architectures')], {
      stdout: 'pipe', stderr: 'pipe', env: { ...process.env, PATH: `${dir}:${process.env.PATH}`, NATIVE_READING: native, WASM_READING: wasm },
    });
    return { status: await child.exited, stderr: await new Response(child.stderr).text() };
  };
  try {
    await mkdir(scripts, { recursive: true });
    await mkdir(target, { recursive: true });
    await command('cargo', 'exit 0\n');
    await command('bun', `case "$*" in
  *'--name cells_digest '*) printf '%s\\n' '${join(target, 'cells-digest')}' ;;
  *'--name cells_digest_wasm '*) printf '%s\\n' '${join(target, 'cells-digest.wasm')}' ;;
  *'--name measure '*) printf '%s\\n' '${join(target, 'measure-runner')}' ;;
  *) printf %s "$WASM_READING" ;;
esac
`);
    await command('rustc', "printf 'host: test-host\\n'\n");
    await writeFile(join(target, 'cells-digest'), '#!/bin/sh\nprintf %s "$NATIVE_READING"\n', { mode: 0o755 });
    const source = await readFile('game/trials/cells/scripts/two-architectures', 'utf8');
    const nativeGuard = "[ -n \"$native\" ] || { echo 'native digest did not run or was empty' >&2; exit 1; }\n";
    const wasmGuard = "[ -n \"$wasm\" ] || { echo 'wasm32 digest did not run or was empty' >&2; exit 1; }\n";
    const native = await runGate(source, '', 'same');
    assert(native.status !== 0 && /native digest did not run or was empty/.test(native.stderr), 'empty native reading was not refused by its guard');
    const wasm = await runGate(source, 'same', '');
    assert(wasm.status !== 0 && /wasm32 digest did not run or was empty/.test(wasm.stderr), 'empty wasm reading was not refused by its guard');
    assert.equal((await runGate(source, 'same', 'same')).status, 0, 'two successful readings did not compare');
    assert(!/native digest/.test((await runGate(source.replace(nativeGuard, ''), '', 'same')).stderr), 'seeded missing native guard was not exposed');
    assert(!/wasm32 digest/.test((await runGate(source.replace(wasmGuard, ''), 'same', '')).stderr), 'seeded missing wasm guard was not exposed');

    await command('sysctl', "printf '{ 1.0 1.0 1.0 }\\n'\n");
    const runnerLog = join(dir, 'runner.log');
    await writeFile(join(target, 'measure-runner'), '#!/bin/sh\nprintf ran > "$RUNNER_LOG"\nexit 7\n', { mode: 0o755 });
    const measure = await readFile('game/trials/cells/scripts/measure', 'utf8');
    const runMeasure = async text => {
      await writeFile(join(scripts, 'measure'), text, { mode: 0o755 });
      await rm(runnerLog, { force: true });
      const child = Bun.spawn(['sh', join(scripts, 'measure'), '1'], { stdout: 'ignore', stderr: 'ignore', env: { ...process.env, PATH: `${dir}:${process.env.PATH}`, CELLS_TARGET: target, CELLS_BUILDS: 'native-z', RUNNER_LOG: runnerLog } });
      return child.exited;
    };
    assert.equal(await runMeasure(measure), 7, 'the measure did not propagate its runner exit');
    assert.equal(await readFile(runnerLog, 'utf8'), 'ran', 'the measure did not run its reported runner');
    const suppressed = measure.replace('native-z) reading=$("$native_z" "$ticks" $only) ;;', 'native-z) reading=$("$native_z" "$ticks" $only) || : ;;');
    assert.notEqual(suppressed, measure, 'the runner-suppression seed changed no command');
    assert.equal(await runMeasure(suppressed), 0, 'seeded runner failure was not hidden');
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
